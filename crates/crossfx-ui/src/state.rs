//! What the GUI knows and what the user did to it.
//!
//! This is the port of `FxModel` (`fxsound/Source/GUI/FxModel.h`), minus the broadcaster: instead
//! of views subscribing to change events, each view renders [`UiState`] and returns a list of
//! [`UiAction`]s describing what the user did. The application layer is the only place that turns
//! an action into a real effect — writing a preset, retuning the engine, switching a device — so
//! the whole UI crate stays free of audio and file-system dependencies and can be tested headless.

use crossfx_core::i18n::{tr, tr_args};
use crossfx_core::quiet_output::Levelled;
use crossfx_core::silent_output::Why;
use crossfx_core::{
    AudioDevice, DenoiseLevel, DeviceDirection, DspCompat, Effect, EqBand, LaterFeature,
    ReverbAlgorithm, ReverbStrength, SpectrumFrame, SpeedMode, SpeedRates, ThemeMode, ThemePreset,
    ViewMode, VisualizerStyle, WindowsLook, WindowsParity,
};
use std::time::{Duration, Instant};

/// How long a notice stays on screen before the application clears it (0.4.0 design, §11).
pub const NOTICE_LIFETIME: Duration = Duration::from_secs(4);

/// VB-Audio's own page for VB-CABLE, which "Get VB-CABLE…" opens. CrossFX never ships VB-CABLE —
/// VB-Audio's licence keeps it to VB-Audio's own download — and never installs it: it only links
/// here.
pub const VB_CABLE_PAGE: &str = "https://vb-audio.com/Cable/";
/// The button that opens [`VB_CABLE_PAGE`].
pub const GET_VB_CABLE: &str = "Get VB-CABLE…";
/// Why no microphone can be picked ([`UiState::microphone_needs_cable`]): the notice of a click on a
/// greyed one, with [`GET_VB_CABLE`], its tooltip, and the command line's answer.
pub const MICROPHONE_NEEDS_CABLE: &str = "Process the microphone through a virtual cable \
                                          (VB-CABLE). Choose in Settings > Experimental > Audio \
                                          input.";
/// Beside it in Settings > Audio.
pub const NO_CABLE: &str = "No virtual cable installed";
/// Its tooltip: whose VB-CABLE is, and what
/// installing it takes.
pub const VB_CABLE_EXPLAINED: &str = "VB-CABLE is VB-Audio's donationware, which you install \
yourself (administrator rights; Windows may ask for a restart). It is not part of CrossFX.";

/// A link a notice offers beside its text, as a button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoticeLink {
    /// VB-Audio's page for VB-CABLE ([`VB_CABLE_PAGE`]), with a notice that CrossFX has no
    /// virtual device to work through, on a Windows whose active endpoints hold no virtual cable
    /// of any maker's (the app's `platform::cable_missing`).
    VbCable,
    /// «Установить скрипт…»: CrossFX's landing page that installs the browser script, with the
    /// notice that a speed mode was chosen and no script has ever connected (design §5.2).
    BrowserScript,
    /// «Обновить…»: the same page, with the notice that a script older than the one CrossFX
    /// serves is polling.
    BrowserScriptUpdate,
    /// "Download CrossFX setup…": CrossFX's latest release ([`CROSSFX_RELEASES_PAGE`]), with notice
    /// E3's driver variant in the setup edition (the selector design §7.9): CrossFX's setup
    /// installs the FxSound driver.
    CrossfxSetup,
    /// "CrossFX releases…": the same page, with E3's driver variant in the `.msi` edition, where
    /// `setup.exe` does not run over the `.msi` and the remedy is the `.msi`'s own (the driver
    /// design §4.1, "Buttons").
    CrossfxReleases,
    /// "CrossFX releases…": the page of a newer CrossFX the update check found. The application
    /// knows which.
    NewRelease,
    /// "Try again", with the notices N1–N3 and N8 (the driver design §4.6, §4.7): a lane stopped
    /// for another application's exclusive use, or stood aside in a fight over the FxSound device,
    /// makes one attempt again (`UiToAudio::Restart`).
    TryAgain,
    /// "Step aside for `<name>`", with notice N10 (the driver design §4.7; rev 2 §4.9, the owner's
    /// decision of 2026-12-06): CrossFX stands aside for the program the notice names, for as long
    /// as it runs (1.1.5). The payload is that program, as the notice names it: the button shows it
    /// ([`step_aside_label`], elided to [`STEP_ASIDE_NAME_CHARS`]) and acts on it.
    StepAside(String),
    /// "Process in CrossFX again", with notice N8 of a program stood aside for at the user's word
    /// (1.1.5): CrossFX processes the sound again, and does not ask about that program while it
    /// runs (`UiToAudio::ProcessAgain`).
    ProcessAgain,
    /// "Open Windows settings", with the notice that a real device is muted or at 0 %: the page of
    /// the output with this endpoint ID in Windows' settings.
    WindowsSettings(String),
    /// "Level", with the notice that the real device with this endpoint ID is low
    /// ([`crossfx_core::quiet_output`]). "Leave it" stands beside it ([`NoticeLink::second`]).
    Level(String),
    /// [`Self::WindowsSettings`] in that notice's "Level"'s place, for a device CrossFX cannot level
    /// ([`crossfx_core::quiet_output::Quiet::by_hand`]).
    LevelByHand(String),
    /// "Leave it": that device's low level is the user's choice.
    LeaveQuiet(String),
    /// "Device effects…", with the notice of a finding about the devices' effects: Settings > Audio
    /// with that dialog open.
    DeviceEffects,
    /// "Cable names…", with the notice of the virtual cable's new names: Settings > Audio with that
    /// dialog open.
    CableNames,
    /// "Install driver": install the FxSound driver CrossFX's setup carries from the installed
    /// helper and package, after the window's confirmation (`crossfx-driver-setup.exe install`).
    /// Shown in place of the setup/releases link where the files are present locally, and as the
    /// button of the offer after the original FxSound is gone.
    InstallDriver,
    /// "Audio input:": opens Settings > Experimental > Audio input (1.2.1), where the microphone
    /// path is chosen between APO for the microphone and a virtual cable.
    AudioInput,
}

/// The button that opens Settings > Experimental > Audio input ([`NoticeLink::AudioInput`]).
pub const AUDIO_INPUT_BUTTON: &str = "Audio input:";
/// What that button does, on hover.
pub const AUDIO_INPUT_NOTE: &str = "Choose how the microphone is processed: with APO or \
                                    through a virtual cable.";
/// The button that installs the FxSound driver CrossFX's setup carries ([`NoticeLink::InstallDriver`]).
pub const INSTALL_DRIVER_BUTTON: &str = "Install driver";
/// What it does, on hover.
pub const INSTALL_DRIVER_NOTE: &str = "Installs the FxSound driver that CrossFX's setup carries. \
                                        Windows asks for administrator permission.";

/// The button that opens a device's own page in Windows' settings.
pub const OPEN_WINDOWS_SETTINGS: &str = "Open Windows settings";
/// Presets by application on Windows (item 3.6, design S §6, strings W0–W8).
pub const RULE_BY_APP_HEADING: &str = "Preset by application";
/// W1: what one at a time means for everything CrossFX processes.
pub const RULE_BY_APP_ONE_PRESET: &str = "On Windows one preset works at a time: while an application with its own preset is in charge, that preset applies to everything CrossFX processes.";
/// W2: when another application's window may switch the preset.
pub const RULE_BY_APP_FRONT: &str = "While something else is playing, only the application whose window is in front can switch the preset.";
/// W3: the preset box's tooltip while a rule is in force.
pub const RULE_BY_APP_TOOLTIP: &str =
    "Chosen for %s in Settings > Applications. Changes you make now go into this preset.";
/// W4: a hand pick while a rule is in force.
pub const RULE_BY_APP_OVERRIDE_NOTICE: &str =
    "This preset plays until %s stops. To change it for good, open Settings > Applications.";
/// W5: the empty Applications list on Windows.
pub const RULE_BY_APP_NO_APPS: &str = "No application has played through CrossFX yet";
/// W6: --undo_preset and --overwrite_preset refused just after an automatic switch.
pub const RULE_BY_APP_JUST_CHANGED: &str =
    "The preset has just changed to %s. Nothing was saved or undone.";
/// W7: the sound mode selector's short App presets line on Windows.
pub const RULE_BY_APP_SHORT: &str = "One at a time";
/// W8: its long form in the Details dialog.
pub const RULE_BY_APP_LONG: &str = "The application's preset applies to all the sound";

/// The button that opens the dialog of [`crate::dialogs::device_effects`].
pub const DEVICE_EFFECTS_BUTTON: &str = "Device effects…";

/// The button that opens the dialog of [`crate::dialogs::cable_names`].
pub const CABLE_NAMES_BUTTON: &str = "Cable names…";
/// The one notice of the virtual cable's names: the old one of the device that has a new one — of
/// the one programs record from, where both sides have — and the new.
pub const CABLE_NAMED: &str = "The virtual cable has a new name: %s is now %s. To have the old \
                               name back, open Settings > Audio > Cable names…";

/// The notice that the real device is muted, while there is sound to be heard from it.
pub const SILENT_MUTED: &str = "No sound: %s is muted in Windows.";
/// The notice that the real device's slider is at 0 %, likewise.
pub const SILENT_ZERO: &str = "No sound: %s is at 0% in Windows.";

/// The notice that nothing is heard of the real device labelled `device`, and `why`.
#[must_use]
pub fn silent_notice(why: Why, device: &str) -> String {
    match why {
        Why::Muted => tr_args(SILENT_MUTED, &[device]),
        Why::Zero => tr_args(SILENT_ZERO, &[device]),
    }
}

/// The notice that a real device is low: its name and its level.
pub const QUIET_OUTPUT: &str = "It is quieter than Windows shows: %s is at %s.";
/// The button that levels it.
pub const LEVEL_BUTTON: &str = "Level";
/// What [`LEVEL_BUTTON`] does, on hover.
pub const LEVEL_NOTE: &str = "What you hear stays as loud as it is, and Windows' slider then sets \
                              the whole volume. While CrossFX plays to the device, the device \
                              itself is at its full level; if another program plays straight to \
                              it, CrossFX lowers the device's volume within about a twentieth of \
                              a second, and raises it again only after a time of silence. When \
                              CrossFX closes, the device gets the volume you hear.";
/// The button that keeps it as it is.
pub const LEAVE_QUIET_BUTTON: &str = "Leave it";
/// [`LEVEL_BUTTON`] did it; Settings > Audio says so of the device from then on.
pub const KEPT_OUTPUT: &str = "CrossFX keeps the volume of %s in line with Windows' slider.";
/// The button beside it that ends it.
pub const STOP_LEVELLING_BUTTON: &str = "Stop";
/// What [`STOP_LEVELLING_BUTTON`] does, on hover.
pub const STOP_LEVELLING_NOTE: &str = "The device gets the volume you hear now, and Windows' \
                                       slider goes to 100%. After that CrossFX leaves the \
                                       device's volume alone.";
/// [`STOP_LEVELLING_BUTTON`] did it.
pub const LEVELLING_STOPPED: &str = "CrossFX no longer changes the volume of %s.";
/// It would take a level below what the virtual device has.
pub const LEVEL_TOO_QUIET: &str =
    "Windows' slider does not go low enough to level %s. Nothing was changed.";
/// Another program plays to the real device itself.
pub const LEVEL_IN_USE: &str =
    "Another program plays straight to %s and would become much louder. Nothing was changed.";
/// A device refused, or somebody moved a level meanwhile.
pub const LEVEL_FAILED: &str = "The volume could not be changed.";

/// The notice that the real device labelled `device` is low, at `percent`.
#[must_use]
pub fn quiet_notice(device: &str, percent: u8) -> String {
    tr_args(
        QUIET_OUTPUT,
        &[device, &crate::speed::percent_text(percent)],
    )
}

/// What Settings > Audio says of the levelled device labelled `device`.
#[must_use]
pub fn kept_output(device: &str) -> String {
    tr_args(KEPT_OUTPUT, &[device])
}

/// Why there is nothing to level, in Settings > Audio beside the grey [`LEVEL_BUTTON`].
pub const LEVEL_FULL: &str = "%s is at its full volume.";
/// The power is off, there is no output, or another program is in front.
pub const LEVEL_NOT_THROUGH: &str = "The sound does not go through CrossFX now.";
pub const LEVEL_UNKNOWN: &str = "The volume of %s cannot be read.";
/// The lane plays to a virtual device the user picked.
pub const LEVEL_VIRTUAL: &str = "%s is a virtual device: there is nothing to level.";
/// The output runs through the APO: no virtual device stands before the real one, so the two
/// levels "Level" brings together are one.
pub const LEVEL_APO: &str = "In APO mode there is nothing to level: there is no virtual device, \
                             and Windows' slider sets the whole volume.";
/// A device that is not low, with [`OPEN_WINDOWS_SETTINGS`]
/// ([`crossfx_core::quiet_output::Quiet::by_hand`]).
pub const LEVEL_OWN: &str = "%s sets its volume itself.";

/// The most characters of a device's name in that row: with them every sentence keeps to its lines.
pub const LEVEL_ROW_NAME_CHARS: usize = 40;

/// `name` as that row has it.
#[must_use]
pub fn level_row_name(name: &str) -> String {
    elide(name, LEVEL_ROW_NAME_CHARS)
}

/// What is said of a click on [`LEVEL_BUTTON`] or [`STOP_LEVELLING_BUTTON`] for the device labelled `device`.
#[must_use]
pub fn levelled_notice(outcome: Levelled, device: &str) -> String {
    match outcome {
        Levelled::Done => kept_output(device),
        Levelled::Stopped => tr_args(LEVELLING_STOPPED, &[device]),
        Levelled::TooQuiet => tr_args(LEVEL_TOO_QUIET, &[device]),
        Levelled::InUse => tr_args(LEVEL_IN_USE, &[device]),
        Levelled::Failed | Levelled::NotStopped => tr(LEVEL_FAILED),
    }
}

/// The button of the notices N1–N3 and N8.
pub const TRY_AGAIN_LINK: &str = "Try again";
/// What [`TRY_AGAIN_LINK`] does, on hover.
pub const TRY_AGAIN_NOTE: &str = "CrossFX tries the device again.";
/// The button of notice N10, before it named the program; kept for the hover text's place and as
/// the label where no name is known.
pub const STEP_ASIDE_LINK: &str = "Step aside";
/// The button of notice N10 with the program it stands aside for (rev 2 §4.9; the owner's
/// decision of 2026-12-06): `%s` is the program's name, elided to [`STEP_ASIDE_NAME_CHARS`].
pub const STEP_ASIDE_FOR: &str = "Step aside for %s";
/// The most characters of the program's name the button shows, an ellipsis included: the Lite
/// window's one-line strip has to keep room for the notice's text beside it (its fit test bounds
/// the widest table with the widest name this allows, at most half the strip). The notice's text
/// keeps the whole name.
pub const STEP_ASIDE_NAME_CHARS: usize = 12;

/// The program's name as the "Step aside for" button shows it: whole up to
/// [`STEP_ASIDE_NAME_CHARS`] characters, else its first characters and an ellipsis, that many in
/// all.
#[must_use]
pub fn elide_program_name(name: &str) -> String {
    elide(name, STEP_ASIDE_NAME_CHARS)
}

/// `name` in `most` characters, the last an ellipsis where it is longer.
fn elide(name: &str, most: usize) -> String {
    if name.chars().count() <= most {
        return name.to_owned();
    }
    let mut short: String = name.chars().take(most - 1).collect();
    short.push('…');
    short
}

/// The "Step aside for" button's label for `name`, translated, the name elided.
#[must_use]
pub fn step_aside_label(name: &str) -> String {
    if name.is_empty() {
        return tr(STEP_ASIDE_LINK);
    }
    tr_args(STEP_ASIDE_FOR, &[&elide_program_name(name)])
}
/// The button of notice N8 of a program stood aside for at the user's word (1.1.5).
pub const PROCESS_AGAIN_LINK: &str = "Process in CrossFX again";

/// The link button of the notice that a speed mode was chosen while no browser script has ever
/// connected (design §5.2, §5.5): shorter than the Browser tab's «Установить скрипт для
/// браузера…».
pub const INSTALL_SCRIPT_LINK: &str = "Install the script…";
/// What [`INSTALL_SCRIPT_LINK`] does, on hover.
pub const INSTALL_SCRIPT_NOTE: &str =
    "Opens a CrossFX page in the browser that installs the script into your script manager.";
/// The link button of the notice that a newer browser script is served.
pub const UPDATE_SCRIPT_LINK: &str = "Update…";
/// What [`UPDATE_SCRIPT_LINK`] does, on hover.
pub const UPDATE_SCRIPT_NOTE: &str =
    "Opens a CrossFX page in the browser that installs the new version over the old one.";
/// The notice that a speed mode was chosen and no browser script has connected (design §5.2).
pub const SCRIPT_NEEDED_NOTICE: &str =
    "To change the speed of players in the browser, install the browser script";
/// The way to the button that installs it, under that sentence ([`crate::speed::install_path_in`];
/// the owner's finding o3 of 1.1.1): `%s` are the menu button's own name, "Settings", "Browser" and
/// the button, each as the window shows it.
pub const SCRIPT_INSTALL_PATH: &str =
    "%s (the three lines next to the CrossFX name) > %s > %s > %s";
/// The same where a script was seen before and does not answer (finding o4 of 1.1.0).
pub const SCRIPT_SILENT_NOTICE: &str = "The browser script does not answer. Reload the page with \
     the player (F5) or restart the browser. If the script was removed, install it again.";
/// What the user does once a manager has fetched the script, until one answers (finding o5): the
/// window's notice, the line under Settings ▸ Browser's button and the install page.
pub const SCRIPT_FETCHED_NOTICE: &str = "Confirm the installation in your script manager, then \
     reload the tabs with players (F5). If the speed does not change, close the browser completely \
     and open it again.";
/// The notice that a script older than the one CrossFX serves is polling (design §5.2).
pub const SCRIPT_UPDATE_NOTICE: &str = "A new version of the browser script is available";

/// CrossFX's latest release on GitHub: where its setup program, its `.msi` and its `.zip` are, and
/// what the buttons that offer the FxSound driver CrossFX's setup installs open (notice E3's
/// driver variant; the driver design §4.1's "Buttons").
pub const CROSSFX_RELEASES_PAGE: &str = "https://github.com/blackixxce12/CrossFX/releases/latest";
/// The button that opens [`CROSSFX_RELEASES_PAGE`] where CrossFX's setup program is the remedy: the
/// setup edition and the `.zip`.
pub const DOWNLOAD_SETUP_LINK: &str = "Download CrossFX setup…";
/// The button that opens [`CROSSFX_RELEASES_PAGE`] in the `.msi` edition, whose remedy is the
/// `.msi`'s own: `setup.exe` does not run over it.
pub const CROSSFX_RELEASES_LINK: &str = "CrossFX releases…";
/// What either of them does, on hover.
pub const CROSSFX_RELEASES_NOTE: &str = "Opens the page of CrossFX's latest release on GitHub.";

impl NoticeLink {
    /// The button's label, translated.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::VbCable => tr(GET_VB_CABLE),
            Self::BrowserScript => tr(INSTALL_SCRIPT_LINK),
            Self::BrowserScriptUpdate => tr(UPDATE_SCRIPT_LINK),
            Self::CrossfxSetup => tr(DOWNLOAD_SETUP_LINK),
            Self::CrossfxReleases | Self::NewRelease => tr(CROSSFX_RELEASES_LINK),
            Self::TryAgain => tr(TRY_AGAIN_LINK),
            Self::StepAside(name) => step_aside_label(name),
            Self::ProcessAgain => tr(PROCESS_AGAIN_LINK),
            Self::WindowsSettings(_) | Self::LevelByHand(_) => tr(OPEN_WINDOWS_SETTINGS),
            Self::DeviceEffects => tr(DEVICE_EFFECTS_BUTTON),
            Self::CableNames => tr(CABLE_NAMES_BUTTON),
            Self::InstallDriver => tr(INSTALL_DRIVER_BUTTON),
            Self::AudioInput => tr(AUDIO_INPUT_BUTTON),
            Self::Level(_) => tr(LEVEL_BUTTON),
            Self::LeaveQuiet(_) => tr(LEAVE_QUIET_BUTTON),
        }
    }

    /// The button that stands after this one in the same notice.
    #[must_use]
    pub fn second(&self) -> Option<Self> {
        match self {
            Self::Level(device) | Self::LevelByHand(device) => {
                Some(Self::LeaveQuiet(device.clone()))
            }
            _ => None,
        }
    }

    /// What the button says on hover, translated: the note that goes with the link, where its label
    /// does not say it all.
    #[must_use]
    pub fn note(&self) -> Option<String> {
        Some(match self {
            Self::VbCable => tr(VB_CABLE_EXPLAINED),
            Self::BrowserScript => tr(INSTALL_SCRIPT_NOTE),
            Self::BrowserScriptUpdate => tr(UPDATE_SCRIPT_NOTE),
            Self::CrossfxSetup | Self::CrossfxReleases | Self::NewRelease => {
                tr(CROSSFX_RELEASES_NOTE)
            }
            Self::TryAgain => tr(TRY_AGAIN_NOTE),
            Self::InstallDriver => tr(INSTALL_DRIVER_NOTE),
            Self::AudioInput => tr(AUDIO_INPUT_NOTE),
            Self::Level(_) => tr(LEVEL_NOTE),
            // N10's and N8's own sentences say what these do.
            Self::StepAside(_)
            | Self::ProcessAgain
            | Self::WindowsSettings(_)
            | Self::LevelByHand(_)
            | Self::DeviceEffects
            | Self::CableNames
            | Self::LeaveQuiet(_) => return None,
        })
    }

    /// The page the button opens, where it is a fixed one: VB-Audio's, or CrossFX's releases. The
    /// browser script's page is CrossFX's own, made fresh for each click, a newer release's is the
    /// application's to build, and the others open no web page (`None`): the application acts on
    /// them.
    #[must_use]
    pub const fn url(&self) -> Option<&'static str> {
        match self {
            Self::VbCable => Some(VB_CABLE_PAGE),
            Self::CrossfxSetup | Self::CrossfxReleases => Some(CROSSFX_RELEASES_PAGE),
            Self::BrowserScript
            | Self::BrowserScriptUpdate
            | Self::NewRelease
            | Self::TryAgain
            | Self::StepAside(_)
            | Self::ProcessAgain
            | Self::WindowsSettings(_)
            | Self::Level(_)
            | Self::LevelByHand(_)
            | Self::LeaveQuiet(_)
            | Self::DeviceEffects
            | Self::CableNames
            | Self::InstallDriver
            | Self::AudioInput => None,
        }
    }
}

/// Why CrossFX's own reverb cannot sound (`--status`'s `reverb_reason`, design §2.3, §3.3), as
/// far as the window says it. The power is not among them: with it off the mode is Normal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeedReverbTrouble {
    /// The original FxSound runs, and CrossFX's output lane stands aside for it.
    OriginalFxSound,
    /// CrossFX has no output lane.
    NoOutputLane,
    /// Linux: every browser stream is on a per-application route.
    BrowserNotOnLane,
    /// Windows APO mode: the effect cannot apply the chosen custom reverb type (an older APO or
    /// one not processing).
    ApoCannotApplyReverb,
}

/// The first browser script revision with the additions of 1.3.0.
pub const ADDITIONS_SCRIPT_REV: u32 = 8;

/// What the window knows of the browser script (the application's `BrowserStatus`, design
/// §5.4), for the status lines of §3.3.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrowserSummary {
    /// The loopback server listens.
    pub listening: bool,
    /// It cannot: all four of its ports are held by other programs.
    pub ports_busy: bool,
    /// Frames that polled within the last 90 s.
    pub frames: u32,
    /// Players playing with a speed or a reverb of CrossFX's, the mode's or a site rule's, over all
    /// frames. Others may be playing: a live stream, or a site whose rule is Normal.
    pub playing: u32,
    /// Of those, reverbed in the page.
    pub reverb_in_page: u32,
    /// Frames whose script answered a second copy's probe.
    pub duplicates: u32,
    /// Frames of a manager that is not supported.
    pub unsupported_handlers: u32,
    /// The script revision CrossFX serves.
    pub script: u32,
    /// The oldest revision among the polling frames, if any polls.
    pub oldest_script: Option<u32>,
    /// The newest revision ever seen polling, 0 for never.
    pub script_seen: u32,
    /// `browser.toml` could not be read yet, so a script may have been seen before.
    pub script_unknown: bool,
    /// A script was seen before and does not answer: a browser plays, and nothing asks.
    pub script_silent: bool,
    /// A manager has fetched the script through an install link, and none has answered since.
    pub script_fetched: bool,
    /// Days since a script last polled, if one ever did.
    pub last_seen_days: Option<u32>,
    /// The players are to get the reverb somewhere: in the selected mode, or by a site's rule
    /// ([`crossfx_core::Settings::speed_reverb_asked`]).
    pub reverb_asked: bool,
    /// Why CrossFX's reverb cannot sound now, if it cannot. Known also when none is asked for.
    pub reverb_trouble: Option<SpeedReverbTrouble>,
    /// The preferred-port line (design §2.2), translated, while the server listens on a later
    /// candidate.
    pub port_line: Option<String>,
    /// Requests for the script under a dead install link: a Greasemonkey 4 update check, or an
    /// old link (design §2.4).
    pub stale_install_fetches: u64,
    /// A ScriptCat frame polls while ScriptCat is not an official manager but should work
    /// (`SCRIPTCAT_STATUS` `ShouldWork` or `Unchecked`, design §2.1, 9.N2): Settings ▸ Browser
    /// shows the note that says so.
    pub scriptcat_unofficial: bool,
    /// The managers every recommendation names, translated: "Tampermonkey or Violentmonkey", or
    /// with ScriptCat while it is official (`managers::recommended`). Empty: the two-name form.
    pub managers: String,
    /// The script's key was made anew this run (`browser.toml` lost or damaged) and no script has
    /// polled with it since: every copy installed before needs installing again (design §2.4,
    /// "Key changed"), and the tab's button says «Установить заново…».
    pub key_lost: bool,
}

impl BrowserSummary {
    /// Whether some page still runs a script without the additions of 1.3.0: the speeds outside
    /// 0.5×–2×, the reverb in Normal, the rules for sites, the keys and the badge need
    /// [`ADDITIONS_SCRIPT_REV`]. False while nothing polls.
    #[must_use]
    pub fn script_lacks_additions(&self) -> bool {
        self.oldest_script
            .is_some_and(|revision| revision < ADDITIONS_SCRIPT_REV)
    }

    /// No browser script has ever connected, and none polls now, or the one that did does not
    /// answer: the modes that need one are greyed ([`UiState::speed_mode_greyed`]). Not while that
    /// cannot be known.
    #[must_use]
    pub const fn script_missing(&self) -> bool {
        self.script_silent || (self.script_seen == 0 && self.frames == 0 && !self.script_unknown)
    }
}

/// One preset as the combo box needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetEntry {
    pub name: String,
    /// `true` for a preset that ships with the app and cannot be overwritten or deleted.
    pub factory: bool,
    /// `true` when the user has unsaved changes; drawn as a trailing `*`.
    pub modified: bool,
}

/// An application the engine runs through a preset of its own (`docs/0.4.0-apps.md`): what the
/// Pro window's preset list says on hover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutedApp {
    /// The lane whose route the application's streams are on.
    pub direction: DeviceDirection,
    /// The application's name as the Applications pane shows it.
    pub name: String,
    /// The preset its route runs.
    pub preset: String,
}

/// Why echo cancellation, asked for, is not running — as far as the interface says it. The
/// engine's own words, a module path and an OS error among them, stay in the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EchoCancelTrouble {
    /// The canceller could not be loaded: PipeWire's echo-cancel module or its WebRTC library is
    /// missing, or refused.
    NotLoaded,
    /// It was running and went away by itself.
    Stopped,
    /// It waits for the speakers it takes the echo of.
    WaitingForSpeakers,
    /// Another application holds the speakers it takes the echo of in exclusive mode (Windows).
    SpeakersInUse,
    /// No device the user hears was found to take the echo from (Windows): the remedy is a pick
    /// under Settings ▸ Microphone ▸ "Echo reference", which the reason names.
    NoReference,
    /// Something this version cannot name. Said as `unavailable` alone.
    Other,
}

/// Settings ▸ Microphone ▸ «Источник эха» / "Echo reference": the device the echo canceller
/// takes its far end from (Windows). One key, which the reason of
/// [`EchoCancelTrouble::NoReference`] names through `%s`, so that the name is changed in one place.
pub const ECHO_REFERENCE: &str = "Echo reference";

/// The tooltip of the choice of [`crossfx_core::EchoListening`] beside "Echo cancellation".
pub const ECHO_LISTENING_HINT: &str = "What you hear the PC on. Headphones: your voice stays whole \
                                       when sound starts to play. Speakers: the echo is removed \
                                       from the start, which can mute your voice for a moment.";

/// [`EchoCancelTrouble::NoReference`]'s reason, `%s` being [`ECHO_REFERENCE`] translated.
pub const NO_ECHO_REFERENCE: &str = "choose a device under “%s”";

/// Settings ▸ Microphone ▸ "Your PC's sound along with the microphone": why the PC sound is not
/// being mixed while the setting is on. Only the engine's stable reason keys reach this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PcSoundTrouble {
    /// Windows without per-process loopback (Windows 10 before build 20348 / Windows 10 in
    /// general below that build): recording programs cannot be excluded, so nothing is added.
    OldWindows,
    /// The programs recording sound or playing on the tapped device could not be identified, or
    /// the process tree could not be read: fail closed.
    Unknown,
    /// No playback device to take the PC's sound from.
    NoOutput,
    /// Windows refused or stopped the capture.
    Unavailable,
    /// Something this version cannot name.
    Other,
}

/// Settings ▸ Microphone ▸ "Your PC's sound along with the microphone".
pub const PC_SOUND_MIC: &str = "Your PC's sound along with the microphone";
/// The honest explanation and privacy warning under that setting.
pub const PC_SOUND_MIC_HINT: &str = "Adds to the processed microphone only what programs play through CrossFX's output device (or the default playback device). A recording program, with its windows, child processes and every process of the same executable, is left out completely; Windows system sounds are not added. Requires per-process loopback (Windows 11, or Windows 10 build 20348 and newer) and works only while a recording program is running; on older Windows, or whenever recording programs or processes cannot be identified, nothing is added. A program that captures only playback (loopback) cannot be detected.";

/// What is added to that while the microphone goes through the APO, which has nowhere to mix in.
pub const PC_SOUND_IN_APO_MODE: &str = "APO cannot add the PC's sound: with this on the \
                                        microphone needs a virtual cable.";

impl PcSoundTrouble {
    /// The short line shown under the setting, translated.
    #[must_use]
    pub fn reason(self) -> Option<String> {
        Some(tr(match self {
            Self::OldWindows => "Not added: this Windows cannot exclude recording programs",
            Self::Unknown => "Not added: could not check recording programs",
            Self::NoOutput => "Not added: no playback device",
            Self::Unavailable | Self::Other => "Not added: Windows refused the capture",
        }))
    }
}

impl EchoCancelTrouble {
    /// The short reason shown after `unavailable`, translated; `None` for [`Self::Other`].
    #[must_use]
    pub fn reason(self) -> Option<String> {
        match self {
            Self::Other => None,
            Self::NoReference => Some(crossfx_core::i18n::tr_args(
                NO_ECHO_REFERENCE,
                &[&tr(ECHO_REFERENCE)],
            )),
            named => Some(tr(match named {
                Self::NotLoaded => "the echo canceller could not be loaded",
                Self::Stopped => "the echo canceller stopped",
                Self::SpeakersInUse => "the speakers are in use by another application",
                Self::WaitingForSpeakers | Self::NoReference | Self::Other => {
                    "waiting for the speakers"
                }
            })),
        }
    }
}

/// Everything the views draw.
#[derive(Debug, Clone)]
pub struct UiState {
    // ---- master ----------------------------------------------------------------------------
    pub power: bool,
    pub theme: ThemeMode,
    /// Selected global theme preset; `Default` follows [`UiState::theme`].
    pub theme_preset: ThemePreset,
    /// Selected visualizer animation style (before parity gating).
    pub visualizer_style: VisualizerStyle,
    /// How strongly the visualizer moves, in percent of the original's (before parity gating).
    pub visualizer_intensity: u32,
    /// Whether snowfall is chosen (before parity gating).
    pub snow_animation: bool,
    /// Whether the festive garland is chosen (before parity gating).
    pub garland_animation: bool,
    /// Whether the rainbow wordmark is chosen (before parity gating).
    pub rainbow_wordmark: bool,
    /// The ambient decorations move without sound and with the power off too.
    pub animate_without_sound: bool,
    /// Nobody can see the window although it is neither hidden nor minimised: the screen is
    /// locked, or on Windows the window is on another virtual desktop. The decorations then ask
    /// for no frames.
    pub out_of_sight: bool,
    pub view: ViewMode,

    // ---- presets ---------------------------------------------------------------------------
    pub presets: Vec<PresetEntry>,
    /// Index into `presets`, or `None` when the list is empty.
    pub selected_preset: Option<usize>,

    // ---- devices: two lanes ------------------------------------------------------------------
    /// Every device the engine listed: all outputs first, then all inputs.
    pub devices: Vec<AudioDevice>,
    /// The output lane's device, as an index into `devices`; `None` while the lane is detached.
    pub selected_output: Option<usize>,
    /// The input lane's device, as an index into `devices`; `None` while the lane is detached —
    /// which is the default: the microphone lane only comes up when someone picks a microphone.
    pub selected_input: Option<usize>,
    /// Per lane, the name of the device a lane that is **on** is attached to, or on its way to,
    /// while `devices` does not list it — a Bluetooth headset between its two profiles, the
    /// moments before the first device list. The combo, the tray and the strip show the lane on
    /// that device rather than `Off`, which means switched off and nothing else. `None` whenever
    /// the lane has a selection, and for a lane that is off.
    pub unlisted_output: Option<String>,
    pub unlisted_input: Option<String>,
    /// The **edit direction**: which lane the preset picker, the equalizer, the level controls and
    /// the meters address. Both lanes can run at once; this only says which one the window edits.
    ///
    /// Every field in this struct that describes *a* chain — `presets`, `selected_preset`,
    /// `effects`, the equalizer, the levels, `spectrum`, `audio_active`, `sample_rate` — holds this
    /// direction's copy. The original had no such thing — it only ever sat in front of a playback
    /// endpoint — so everything drawn differently because of this is drawn *only* in the input
    /// direction, where there is no layout to be faithful to.
    pub direction: DeviceDirection,
    /// Whether each lane is actually moving audio right now.
    pub output_active: bool,
    pub input_active: bool,
    /// Where the microphone's live meters come from in the capture APO path; `Off` elsewhere.
    pub capture_meters: crossfx_core::apo::CaptureMetersState,

    // ---- effects ---------------------------------------------------------------------------
    /// The five knobs on the GUI's own `0..=10` scale, indexed by `Effect as usize`.
    pub effects: [f32; Effect::COUNT],

    // ---- equalizer -------------------------------------------------------------------------
    pub eq_on: bool,
    pub eq_bands: Vec<EqBand>,
    /// The filter-width knob, `1.0..=3.0` in steps of `0.5`.
    pub filter_q: f32,
    /// Moves on each time the application ends the equalizer's solo ([`UiAction::SoloBand`]) on
    /// its own: a preset load, a band count, a switch of the edit direction, the power, the Lite
    /// view or the window closing — whether the window asked for it or the command line, the tray,
    /// D-Bus or a device's preset did, with the button still down on the band. A solo in the
    /// window began under the number it saw at the press and ends once the number has moved, so
    /// the window never draws a solo the equalizer has stopped playing.
    pub eq_solo_generation: u64,
    /// Moves on each time the application puts a preset's curve in the window — a pick, an undo,
    /// a device's or an application's preset, from the window or from outside it — including
    /// the curve of the preset already shown, read again. A band held in the window under the
    /// old number stops following the pointer: its curve is gone, even where the new one has the
    /// same name, the same band count and the same lane.
    pub eq_curve_generation: u64,

    // ---- levels ----------------------------------------------------------------------------
    /// `-20..=20` dB in steps of 2.
    pub master_gain_db: f32,
    /// `-20..=20` dB in steps of 1; positive pans right.
    pub balance_db: f32,
    /// The abstract `0..=4` amount, in steps of 0.5.
    pub volume_leveling: f32,

    // ---- live data -------------------------------------------------------------------------
    pub spectrum: SpectrumFrame,
    /// `true` while audio is actually flowing; the visualizer idles otherwise.
    pub audio_active: bool,
    /// The rate the engine is running at, which is the device's, not a preference.
    ///
    /// Read for the equalizer. A band centred at or above half of it cannot be built, so the band
    /// is bypassed, and a bypassed band that still *looks* live is a control that silently does
    /// nothing, which is the one thing CrossFX keeps refusing to ship. And the response curve is
    /// designed at it, as the filters that play are.
    pub sample_rate: u32,
    /// Gain reduction of the three microphone stages, in dB, as positive numbers.
    ///
    /// This field and everything down to `denoise_level` is the **input lane's** telemetry
    /// whichever lane is being edited: the output chain has none of these stages.
    pub gate_reduction_db: f32,
    pub compressor_reduction_db: f32,
    pub deesser_reduction_db: f32,

    // ---- the microphone chain --------------------------------------------------------------
    /// Which of the voice chain's three dynamics stages are switched on.
    ///
    /// All three start off and stay off until an input preset turns them on, which is the whole
    /// of the caution in `sync_input_params_from_state`: nobody has voiced them yet, and an
    /// upgrade must not start gating someone's quiet talker. They live here rather than in the
    /// mapping so that a preset, once there are any, moves them the same way it moves everything
    /// else.
    pub gate_on: bool,
    pub compressor_on: bool,
    pub deesser_on: bool,
    /// Whether the preset asks for RNNoise in front of everything else.
    pub denoise_on: bool,
    /// Whether the two stages that can be asked for and still not run are running: the de-esser
    /// needs a rate that can carry its crossover, and RNNoise exists at 48 kHz and nowhere else.
    /// Asked-for-but-not-running is a third state, and the interface has to be able to say it.
    pub deesser_running: bool,
    pub denoise_running: bool,
    /// The denoiser's voice probability for the last frame, `0.0..=1.0`.
    pub voice_probability: f32,
    /// The microphone's running noise floor, measured before the chain, in dBFS.
    pub noise_floor_db: f32,
    /// What the denoiser and the de-reverb take away, as positive dB.
    pub denoise_reduction_db: f32,
    pub dereverb_reduction_db: f32,
    /// The corner the de-esser actually built, and the one the preset asked for. They differ when
    /// the adaptive mode lowered the corner for a narrow source; zero means "not known".
    pub deesser_hz: f32,
    pub deesser_requested_hz: f32,
    /// The de-reverb stage and echo cancellation, asked for or not.
    pub dereverb_on: bool,
    pub echo_cancel_on: bool,
    /// Whether the echo canceller is actually loaded: asked-for-but-not-running is a third state
    /// here too (a system without the WebRTC module).
    pub echo_cancel_running: bool,
    /// Why the engine says the echo canceller is not running, when it says anything: `None` is
    /// no complaint, which is also the canceller simply not needed yet.
    pub echo_cancel_trouble: Option<EchoCancelTrouble>,
    /// «Звук компьютера вместе с микрофоном» asked for in the settings.
    pub pc_sound_on: bool,
    /// Whether the PC's sound is actually being mixed into the processed microphone.
    pub pc_sound_running: bool,
    /// Why it is not being mixed while asked for, when the engine said so.
    pub pc_sound_trouble: Option<PcSoundTrouble>,
    /// The suppression level in force, with the global override already applied.
    pub denoise_level: DenoiseLevel,

    // ---- chrome ----------------------------------------------------------------------------
    /// A transient message: drawn as a bubble in the Pro window and as a strip in the Lite one.
    ///
    /// A plain `String` rather than a struct carrying its own deadline, so that the views and the
    /// pixel tests can build a state with a notice up in one literal. The clock lives beside it in
    /// [`UiState::notice_clock`], and [`UiState::expire_notification`] — which the application
    /// calls once per poll — clears the notice [`NOTICE_LIFETIME`] after its clock started. The
    /// views only draw it; they never time it.
    ///
    /// **Raise a notice with [`UiState::notify`]**, which sets both and restarts the clock. A text
    /// written straight into this field is stamped on the first poll that sees it, which is enough
    /// for a literal, but the clock is keyed on the text: the same notice raised again while it is
    /// still up would keep the old clock and vanish early.
    pub notification: Option<String>,
    /// The notice last stamped and when. Stamped by the application, never by a view; a text that
    /// differs from `notification` is a new notice whose clock has not started yet.
    pub notice_clock: Option<(String, Instant)>,
    /// The link the notice up offers, drawn beside it as a button; `None` for none. Set by the
    /// application right after it raises the notice: [`UiState::notify`] clears it, so that a
    /// later notice never carries an earlier one's link.
    pub notice_link: Option<NoticeLink>,
    /// What the title bar's ✕ and minimise button do now, for their tooltips: hide the window to
    /// the tray. Without a tray ✕ closes the window; the button minimises wherever the desktop has
    /// a minimised state.
    pub close_hides_to_tray: bool,
    pub minimise_hides_to_tray: bool,
    /// Suppresses every tooltip, matching the `hide_help_tooltips` setting.
    pub hide_tooltips: bool,
    /// The level of «Как в оригинальном FxSound LLC» / "Like the original FxSound LLC" in force —
    /// the one the application runs, Everything read from a later version's file already taken as
    /// Interface and sound. From Interface on the window follows the original in the rows of
    /// [`WindowsLook`] ([`UiState::windows_look`]); from Interface and sound on the effect sliders
    /// show and step through the stored values as the original maps them ([`UiState::dsp_compat`]).
    pub windows_parity: WindowsParity,
    /// Whether the microphone is hidden (`Settings::microphone_hidden`): at «Like the original
    /// FxSound LLC» = Everything, and where it is not shown by default until Settings ▸
    /// Experimental ▸ "Microphone processing" allows it (Windows in 1.0). Set by the application; the
    /// window then lists no microphone, offers no lane of it, and never edits it.
    pub microphone_hidden: bool,
    /// On Windows, no virtual cable is installed for the microphone's lane to play to: the
    /// microphones are greyed, and a click on one brings the notice that says so. Set by the
    /// application; never on Linux.
    pub microphone_needs_cable: bool,
    /// Whether the APO could process the microphone instead: the words of why the list is grey
    /// name both ways then.
    pub microphone_could_use_apo: bool,
    /// The ids of the microphones the list marks "no APO": the APO processes the microphone, or
    /// would, and cannot be used on these ([`crate::modes::ModesPane::microphone_mark`]).
    pub microphones_without_apo: Vec<String>,

    // ---- per-application presets -------------------------------------------------------------
    /// Every application the engine has moved onto a route of its own, both lanes, in the order
    /// it reported them. The preset list's tooltip lists the edit direction's.
    pub routed_apps: Vec<RoutedApp>,
    /// On Windows, the application whose own preset is in force in the output lane while the
    /// preset heard is the rule's own (not a hand pick): shown after the preset's name
    /// (`Gaming · Battlefield 6`, item 3.6, design S §6). `None` on Linux, on the microphone lane
    /// and while a hand pick overrides the rule.
    pub rule_app: Option<String>,

    // ---- speed modes (item 3.10) -------------------------------------------------------------
    /// The selected speed mode (design §3): the selector's segment, the menus' checked row.
    pub speed_mode: SpeedMode,
    /// The mode in effect: Normal with the power off or the speed modes hidden.
    pub speed_effective: SpeedMode,
    /// Each rate mode's rate.
    pub speed_rates: SpeedRates,
    /// Slowed + Reverb's reverb strength.
    pub reverb_strength: ReverbStrength,
    /// «Запоминать режим скорости после перезапуска».
    pub speed_mode_remember: bool,
    /// The speed modes are hidden: by «Показывать режимы скорости» or at «Like the original
    /// FxSound LLC» = Everything. No selector, no menu rows.
    pub speed_modes_hidden: bool,
    /// «Wider speed range (0.25×–4×)»: what [`SpeedMode::rate_range_in`] and
    /// [`SpeedMode::quick_values_in`] are asked with.
    pub speed_wide_range: bool,
    /// «Also add the reverb in: Normal» and «… Speed» ([`UiState::mode_has_reverb`]).
    pub speed_reverb_in_normal: bool,
    pub speed_reverb_in_speed: bool,
    /// The type of the reverb, one for every mode that has it.
    pub reverb_algorithm: ReverbAlgorithm,
    /// What the window knows of the browser script.
    pub browser: BrowserSummary,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            power: true,
            theme: ThemeMode::Dark,
            theme_preset: ThemePreset::Default,
            visualizer_style: VisualizerStyle::Classic,
            visualizer_intensity: crossfx_core::settings::VISUALIZER_INTENSITY,
            snow_animation: false,
            garland_animation: false,
            rainbow_wordmark: false,
            animate_without_sound: false,
            out_of_sight: false,
            view: ViewMode::Pro,
            presets: Vec::new(),
            selected_preset: None,
            devices: Vec::new(),
            selected_output: None,
            selected_input: None,
            unlisted_output: None,
            unlisted_input: None,
            direction: DeviceDirection::Output,
            output_active: false,
            input_active: false,
            capture_meters: crossfx_core::apo::CaptureMetersState::Off,
            effects: [0.0; Effect::COUNT],
            eq_on: true,
            eq_bands: crossfx_core::eq::default_bands(),
            filter_q: 1.0,
            eq_solo_generation: 0,
            eq_curve_generation: 0,
            master_gain_db: 0.0,
            balance_db: 0.0,
            volume_leveling: 0.0,
            spectrum: [0.0; crossfx_core::NUM_SPECTRUM_BARS],
            audio_active: false,
            sample_rate: 48_000,
            gate_reduction_db: 0.0,
            compressor_reduction_db: 0.0,
            deesser_reduction_db: 0.0,
            gate_on: false,
            compressor_on: false,
            deesser_on: false,
            denoise_on: false,
            deesser_running: false,
            denoise_running: false,
            voice_probability: 0.0,
            noise_floor_db: -100.0,
            denoise_reduction_db: 0.0,
            dereverb_reduction_db: 0.0,
            deesser_hz: 0.0,
            deesser_requested_hz: 0.0,
            dereverb_on: false,
            echo_cancel_on: false,
            echo_cancel_running: false,
            echo_cancel_trouble: None,
            pc_sound_on: false,
            pc_sound_running: false,
            pc_sound_trouble: None,
            denoise_level: DenoiseLevel::default(),
            notification: None,
            notice_clock: None,
            notice_link: None,
            close_hides_to_tray: false,
            minimise_hides_to_tray: false,
            hide_tooltips: false,
            windows_parity: WindowsParity::Off,
            microphone_hidden: false,
            microphone_needs_cable: false,
            microphone_could_use_apo: false,
            microphones_without_apo: Vec::new(),
            routed_apps: Vec::new(),
            rule_app: None,
            speed_mode: SpeedMode::Original,
            speed_effective: SpeedMode::Original,
            speed_rates: SpeedRates::default(),
            reverb_strength: ReverbStrength::DEFAULT,
            speed_mode_remember: false,
            speed_modes_hidden: false,
            speed_wide_range: false,
            speed_reverb_in_normal: false,
            speed_reverb_in_speed: false,
            reverb_algorithm: ReverbAlgorithm::default(),
            browser: BrowserSummary::default(),
        }
    }
}

impl UiState {
    /// Whether the window follows the original in `look` at the level in force.
    #[must_use]
    pub const fn windows_look(&self, look: WindowsLook) -> bool {
        self.windows_parity.windows_look(look)
    }

    /// The visualizer animation style in effect: the chosen one, except the classic style
    /// from «Like the original FxSound LLC» = Interface on.
    #[must_use]
    pub const fn effective_visualizer_style(&self) -> VisualizerStyle {
        if self.windows_parity.keeps(LaterFeature::VisualizerModes) {
            self.visualizer_style
        } else {
            VisualizerStyle::Classic
        }
    }

    /// How strongly the visualizer moves, 1.0 being the original's: as chosen, except the
    /// original's from «Like the original FxSound LLC» = Interface on, as its style.
    #[must_use]
    pub fn effective_visualizer_intensity(&self) -> f32 {
        if self.windows_parity.keeps(LaterFeature::VisualizerModes) {
            self.visualizer_intensity as f32 / 100.0
        } else {
            1.0
        }
    }

    /// Whether snowfall is painted: chosen, and not given way to the original's look at
    /// this Windows-parity level.
    #[must_use]
    pub const fn snow_active(&self) -> bool {
        self.snow_animation && self.windows_parity.keeps(LaterFeature::Themes)
    }

    /// Whether the festive garland is painted.
    #[must_use]
    pub const fn garland_active(&self) -> bool {
        self.garland_animation && self.windows_parity.keeps(LaterFeature::Themes)
    }

    /// Whether the rainbow wordmark is available: chosen, and not given way to the original's
    /// look at this Windows-parity level.
    #[must_use]
    pub const fn rainbow_wordmark_active(&self) -> bool {
        self.rainbow_wordmark && self.windows_parity.keeps(LaterFeature::RainbowWordmark)
    }

    /// Whether any ambient decoration (snow, garland or the rainbow wordmark) is enabled.
    #[must_use]
    pub const fn ambient_effects_wanted(&self) -> bool {
        self.snow_active() || self.garland_active() || self.rainbow_wordmark_active()
    }

    /// Whether ambient decoration should advance and ask for frames this frame.
    ///
    /// At rest with silent meters it is `false`: the snow and garland do not repaint the window
    /// while nothing plays, unless the user asked for that ([`Self::animate_without_sound`]).
    /// `tail` is true while the visualizer or the logo is still fading after the sound stopped.
    /// Never while the window is [out of sight](Self::out_of_sight).
    #[must_use]
    pub const fn ambient_motion_active(&self, tail: bool) -> bool {
        self.ambient_effects_wanted()
            && !self.out_of_sight
            && (self.animate_without_sound || (self.power && (self.audio_active || tail)))
    }

    /// Whether the ambient decorations look as they do with sound: the garland at its full
    /// brightness, the wordmark in its full colours. With sound, or always when they move without
    /// it.
    #[must_use]
    pub const fn ambient_effects_lit(&self) -> bool {
        self.animate_without_sound || (self.audio_active && self.power)
    }

    /// Whether a help tip CrossFX added to a control the original has is shown: not while
    /// help tips are hidden, and not at «Like the original FxSound LLC» = Interface and above,
    /// where only the original's own tips are ([`WindowsLook::WindowsTooltips`]).
    #[must_use]
    pub const fn crossfx_tips_shown(&self) -> bool {
        !self.hide_tooltips && !self.windows_look(WindowsLook::WindowsTooltips)
    }

    /// Whether the speed mode `mode` is greyed (the owner's decision of 2026-12-07): Slowed, Speed
    /// and Slowed + Reverb, while no browser script has ever connected. A click on it then offers
    /// the script instead of choosing it. The selected mode — a remembered one, or the command
    /// line's — is shown as chosen.
    #[must_use]
    pub fn speed_mode_greyed(&self, mode: SpeedMode) -> bool {
        mode.is_rate_mode() && mode != self.speed_mode && self.browser.script_missing()
    }

    /// Whether `mode` gives the browser's players the reverb, as
    /// [`crossfx_core::Settings::mode_has_reverb`] says.
    #[must_use]
    pub const fn mode_has_reverb(&self, mode: SpeedMode) -> bool {
        match mode {
            SpeedMode::Original => self.speed_reverb_in_normal,
            SpeedMode::Speed => self.speed_reverb_in_speed,
            SpeedMode::Slowed | SpeedMode::SlowedReverb => mode.has_reverb(),
        }
    }

    /// Whether `mode` has anything to choose in the speed popup of the Pro window: a speed, or the
    /// reverb. Normal has none until the reverb is added to it.
    #[must_use]
    pub const fn speed_popup_offered(&self, mode: SpeedMode) -> bool {
        mode.is_rate_mode() || self.mode_has_reverb(mode)
    }

    /// [`Self::crossfx_tips_shown`] for a control of the lane on screen: the level sliders, the
    /// equalizer's bands and its wheels. The microphone lane is CrossFX's own, with nothing in the
    /// original to set it back to, so there those tips go only with "Hide help tips".
    #[must_use]
    pub const fn lane_tips_shown(&self) -> bool {
        self.crossfx_tips_shown()
            || (!self.hide_tooltips && matches!(self.direction, DeviceDirection::Input))
    }

    /// Whether the preset list, and what picks a preset in the window, is offered: always with the
    /// power on, and with it off too except at «Like the original FxSound LLC» = Interface and
    /// above ([`WindowsLook::PresetsNeedPower`], 0.4.0 audit R7).
    #[must_use]
    pub const fn presets_offered(&self) -> bool {
        self.power || !self.windows_look(WindowsLook::PresetsNeedPower)
    }

    /// Whether "Undo Preset Changes" is offered: the menu's item and the preset list's button both
    /// ask here.
    #[must_use]
    pub fn undo_offered(&self) -> bool {
        self.presets_offered() && self.preset().is_some_and(|preset| preset.modified)
    }

    /// Whose mapping of an effect slider to a stored value the window shows: the original's
    /// from «Like the original FxSound LLC» = Interface and sound on (Ambience's straight line,
    /// audit report #39), as the application reads and writes the values
    /// ([`crossfx_core::scale::slider_to_value_in`]).
    #[must_use]
    pub const fn dsp_compat(&self) -> DspCompat {
        DspCompat::for_level(self.windows_parity)
    }

    /// The selected preset, if any.
    #[must_use]
    pub fn preset(&self) -> Option<&PresetEntry> {
        self.selected_preset.and_then(|i| self.presets.get(i))
    }

    /// The preset name with the modified marker the original appends, and no Windows application
    /// suffix: what `--status` reports and what the window's list shows.
    #[must_use]
    pub fn preset_label_plain(&self) -> String {
        match self.preset() {
            Some(preset) if preset.modified => format!("{}*", preset.name),
            Some(preset) => preset.name.clone(),
            None => String::new(),
        }
    }

    /// The name to show in the combo box, with the modified marker the original appends and, on
    /// Windows while a rule is in force, the application's name after a middle dot.
    #[must_use]
    pub fn preset_label(&self) -> String {
        let mut label = self.preset_label_plain();
        if label.is_empty() {
            return label;
        }
        if let Some(app) = &self.rule_app
            && !self.windows_parity.interface()
        {
            label.push_str(" · ");
            label.push_str(app);
        }
        label
    }

    /// One lane's device, as an index into `devices`; `None` while that lane is detached.
    #[must_use]
    pub const fn selection(&self, direction: DeviceDirection) -> Option<usize> {
        match direction {
            DeviceDirection::Output => self.selected_output,
            DeviceDirection::Input => self.selected_input,
        }
    }

    /// Record one lane's device, leaving the other lane's alone.
    pub fn set_selection(&mut self, direction: DeviceDirection, index: Option<usize>) {
        match direction {
            DeviceDirection::Output => self.selected_output = index,
            DeviceDirection::Input => self.selected_input = index,
        }
    }

    /// The edit direction's device index — the one selection 0.3.0 had, now derived.
    #[must_use]
    pub const fn selected_device(&self) -> Option<usize> {
        self.selection(self.direction)
    }

    /// One lane's device, if that lane is attached and the index is still in the list.
    #[must_use]
    pub fn device_for(&self, direction: DeviceDirection) -> Option<&AudioDevice> {
        self.selection(direction)
            .and_then(|i| self.devices.get(i))
            .filter(|device| device.direction == direction)
    }

    /// The edit direction's device, if any.
    #[must_use]
    pub fn device(&self) -> Option<&AudioDevice> {
        self.device_for(self.direction)
    }

    /// The name of the device `direction`'s lane is on while the list does not carry it
    /// ([`UiState::unlisted_output`]).
    #[must_use]
    pub fn unlisted(&self, direction: DeviceDirection) -> Option<&str> {
        match direction {
            DeviceDirection::Output => self.unlisted_output.as_deref(),
            DeviceDirection::Input => self.unlisted_input.as_deref(),
        }
    }

    /// Record the device one lane is on while the list does not carry it, or `None`.
    pub fn set_unlisted(&mut self, direction: DeviceDirection, name: Option<String>) {
        match direction {
            DeviceDirection::Output => self.unlisted_output = name,
            DeviceDirection::Input => self.unlisted_input = name,
        }
    }

    /// Whether the output lane has a device, listed or not.
    #[must_use]
    pub const fn output_enabled(&self) -> bool {
        self.selected_output.is_some() || self.unlisted_output.is_some()
    }

    /// Whether the input lane has a device, listed or not — i.e. whether the microphone lane is
    /// on at all.
    #[must_use]
    pub const fn input_enabled(&self) -> bool {
        self.selected_input.is_some() || self.unlisted_input.is_some()
    }

    /// Whether one lane has a device, listed or not.
    #[must_use]
    pub const fn lane_enabled(&self, direction: DeviceDirection) -> bool {
        match direction {
            DeviceDirection::Output => self.output_enabled(),
            DeviceDirection::Input => self.input_enabled(),
        }
    }

    /// Put up a notice and start its clock now.
    ///
    /// The one way the application raises a notice. The clock restarts even when the same text is
    /// already up: a refusal clicked again three seconds after the first is a new notice, and gets
    /// its full four seconds.
    pub fn notify(&mut self, text: impl Into<String>) {
        let text = text.into();
        self.notice_clock = Some((text.clone(), Instant::now()));
        self.notification = Some(text);
        self.notice_link = None;
    }

    /// Keep the notice up for another [`NOTICE_LIFETIME`] from `now`: the pointer is on it, and
    /// whoever reads it, or reaches for its link, is not to see it go from under them.
    pub fn hold_notification(&mut self, now: Instant) {
        if let Some(text) = &self.notification {
            self.notice_clock = Some((text.clone(), now));
        }
    }

    /// Take the notice down.
    pub fn dismiss_notification(&mut self) {
        self.notification = None;
        self.notice_clock = None;
        self.notice_link = None;
    }

    /// Start the clock of a notice seen for the first time, and clear one that has been up for
    /// [`NOTICE_LIFETIME`]. Returns `true` when it cleared one.
    ///
    /// A notice written straight into `notification` is stamped here, on the first poll that sees
    /// it; one that replaces a notice still on screen gets a clock of its own rather than the
    /// remainder of the old one's.
    pub fn expire_notification(&mut self, now: Instant) -> bool {
        let Some(text) = &self.notification else {
            self.notice_clock = None;
            return false;
        };
        match &self.notice_clock {
            Some((seen, since)) if seen == text => {
                if now.saturating_duration_since(*since) >= NOTICE_LIFETIME {
                    self.dismiss_notification();
                    return true;
                }
                false
            }
            _ => {
                self.notice_clock = Some((text.clone(), now));
                false
            }
        }
    }

    /// One effect on the GUI's `0..=10` scale.
    #[must_use]
    pub fn effect(&self, effect: Effect) -> f32 {
        self.effects[effect as usize]
    }

    /// Whether the controls should be drawn enabled. The original greys everything out when the
    /// power is off (`FxProView.cpp:117-123`); here everything but the device lists and the
    /// preset list, which stay live with the power off (0.4.0 audit R7).
    #[must_use]
    pub const fn controls_enabled(&self) -> bool {
        self.power
    }

    /// Whether the five effect sliders do anything.
    ///
    /// They are the music chain's. A microphone runs the voice chain instead, and the two share
    /// the ten-band equalizer and nothing else — reverberation, stereo widening and a bass lift
    /// are the opposite of what a voice wants. So on a microphone these five are inert, and a
    /// control that is inert has to *look* inert: the alternative is a slider that moves, reads
    /// back the value it was given, and changes nothing anyone can hear.
    #[must_use]
    pub const fn music_effects_apply(&self) -> bool {
        matches!(self.direction, DeviceDirection::Output)
    }

    /// Whether an equalizer band can be built at the current rate.
    ///
    /// A band centred at or above Nyquist has nowhere to sit: the design bypasses it, and the
    /// fader would otherwise be a control that does nothing. The case is not hypothetical — a
    /// Bluetooth headset captures at 16 kHz, where the top two bands of the standard ladder are
    /// both past it.
    #[must_use]
    pub fn band_is_live(&self, band: usize) -> bool {
        // Spelled `2·f0 < fs` rather than `f0 < fs/2` to match `GraphicEq::set_band_boost`
        // character for character. The two are the same number in exact arithmetic and the same
        // number in f32, but this rule is duplicated across a crate boundary — the equalizer keeps
        // it inside `set_band_boost` and offers no function for it — and a duplicated rule that is
        // *written* differently is one that drifts. `crossfx-app` holds the test that keeps the
        // two answering alike, and the response curve, drawn by the equalizer itself, leaves such
        // a band out as the sound does.
        self.eq_bands
            .get(band)
            .is_some_and(|band| band.center_hz * 2.0 < self.sample_rate as f32)
    }

    /// How many of the equalizer's bands the current rate cannot carry.
    #[must_use]
    pub fn dead_band_count(&self) -> usize {
        (0..self.eq_bands.len())
            .filter(|&band| !self.band_is_live(band))
            .count()
    }

    /// Index of the next preset, wrapping, or `None` when there are fewer than two.
    #[must_use]
    pub fn next_preset(&self) -> Option<usize> {
        let count = self.presets.len();
        if count < 2 {
            return None;
        }
        Some(self.selected_preset.map_or(0, |i| (i + 1) % count))
    }

    /// Index of the previous preset, wrapping.
    #[must_use]
    pub fn previous_preset(&self) -> Option<usize> {
        let count = self.presets.len();
        if count < 2 {
            return None;
        }
        Some(
            self.selected_preset
                .map_or(count - 1, |i| (i + count - 1) % count),
        )
    }
}

/// What the equalizer plays while one band is soloed: the solo of `FxEqualizer.cpp:123-210`,
/// on Ctrl+Alt+drag here (`docs/spec/00-architecture.md` D-19).
///
/// Every other band walks down to −10 dB a decibel at a time, thirty steps a second, so the band
/// being dragged is heard on its own; letting go puts the curve back. The walk is a listening aid,
/// not an edit: it never reaches [`UiState::eq_bands`], and the preset is not marked modified,
/// saved or reported with it. Moving the soloed band itself is an edit like any other drag.
#[derive(Debug, Clone, PartialEq)]
pub struct EqSolo {
    /// The band being listened to, which plays its own gain from the curve.
    pub band: usize,
    /// What every band plays meanwhile, in dB, one per band of the curve; the soloed band's own
    /// entry is not read.
    pub gains_db: Vec<f32>,
}

/// Something the user did. Views emit these; the application layer acts on them.
#[derive(Debug, Clone, PartialEq)]
pub enum UiAction {
    /// Toggle the master power.
    TogglePower,
    /// Switch between the Pro and Lite windows.
    ToggleView,
    /// Switch the palette.
    ToggleTheme,

    /// Select a preset by index.
    SelectPreset(usize),
    /// Save the current settings over the selected preset.
    SavePreset,
    /// Save the current settings under a new name.
    SavePresetAs(String),
    /// Discard unsaved changes and reload the selected preset.
    UndoPresetChanges,
    /// Undo Preset Changes bound to the lane and preset the button was offered for (item 3.6,
    /// design S §4.1): ignored when another preset or lane is selected by the time it is clicked.
    UndoPresetChangesFor {
        direction: DeviceDirection,
        name: String,
    },
    /// Delete the selected preset.
    DeletePreset,

    /// Select a device by index into `UiState::devices`, whichever direction it is.
    ///
    /// Kept for the tray and the command line, which name a device rather than a lane: the
    /// application resolves it by the device's own direction to [`UiAction::SelectOutput`] or
    /// [`UiAction::SelectInput`]. The window uses those two directly.
    SelectDevice(usize),
    /// Attach the output lane to this device (an index into `UiState::devices`).
    SelectOutput(usize),
    /// Attach the input lane to this device (an index into `UiState::devices`).
    SelectInput(usize),
    /// Detach the output lane: hand the default back and stop processing playback.
    DetachOutput,
    /// Detach the input lane: stop processing the microphone.
    DetachInput,
    /// Make this lane the one the window edits. Changes nothing the engine does.
    SetEditDirection(DeviceDirection),
    /// Take the notice down before its time is up.
    DismissNotice,
    /// The pointer is on the notice: keep it up ([`UiState::hold_notification`]).
    HoldNotice,
    /// The notice's link was clicked: open its page in the browser.
    OpenNoticeLink(NoticeLink),

    /// Move one effect knob, on the GUI's `0..=10` scale.
    SetEffect(Effect, f32),
    /// Move one equalizer band's gain, in dB.
    SetBandGain(usize, f32),
    /// Move one equalizer band's centre frequency, in Hz.
    SetBandFrequency(usize, f32),
    /// Solo a band (Ctrl+Alt+drag on it), or end the solo with `None`: what the equalizer plays
    /// meanwhile, without touching the curve, the preset or its modified mark.
    SoloBand(Option<EqSolo>),
    /// Switch the equalizer on or off.
    SetEqEnabled(bool),
    /// Change how many bands the equalizer has.
    SetBandCount(usize),
    /// Move the filter-width knob.
    SetFilterQ(f32),
    /// Flatten the equalizer and return the level controls to their defaults.
    RestoreDefaults,

    SetMasterGain(f32),
    SetBalance(f32),
    SetVolumeLeveling(f32),

    /// Choose the speed mode (design §3.2). For a greyed one ([`UiState::speed_mode_greyed`]) the
    /// application offers the browser script instead.
    SetSpeedMode(SpeedMode),
    /// Set a rate mode's rate; the application snaps it to the step and the range.
    SetSpeedRate(SpeedMode, f64),
    /// Set the reverb's strength, per cent, for every mode that has it; snapped likewise.
    SetReverbStrength(u8),
    /// Set the reverb's type, for every mode that has it, at that type's own sliders, as a click
    /// on it in Settings ▸ Browser does.
    SetReverbAlgorithm(ReverbAlgorithm),
    /// «Запоминать режим скорости после перезапуска».
    SetSpeedRemember(bool),
    /// «Показывать режимы скорости».
    SetSpeedModesShown(bool),

    /// Open the settings window.
    OpenSettings,
    /// Open the hamburger menu.
    OpenMenu,
    /// Hide to the tray.
    Minimise,
    /// Close the window.
    Close,
    /// Start dragging the frameless window.
    DragWindow,
}

impl UiAction {
    /// Attach `direction`'s lane to device `index`.
    #[must_use]
    pub const fn select(direction: DeviceDirection, index: usize) -> Self {
        match direction {
            DeviceDirection::Output => Self::SelectOutput(index),
            DeviceDirection::Input => Self::SelectInput(index),
        }
    }

    /// Detach `direction`'s lane.
    #[must_use]
    pub const fn detach(direction: DeviceDirection) -> Self {
        match direction {
            DeviceDirection::Output => Self::DetachOutput,
            DeviceDirection::Input => Self::DetachInput,
        }
    }
}

/// What a view returns after one frame.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct UiResponse {
    pub actions: Vec<UiAction>,
}

impl UiResponse {
    pub fn push(&mut self, action: UiAction) {
        self.actions.push(action);
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }

    #[must_use]
    pub fn contains(&self, action: &UiAction) -> bool {
        self.actions.contains(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_band_above_the_devices_nyquist_limit_is_not_live() {
        // The case is a Bluetooth headset, which captures at 16 kHz: the standard ladder's top two
        // bands, 8640 and 16000 Hz, are both at or past 8 kHz and the design bypasses them. A
        // fader that still looks live there is a control that does nothing.
        let mut state = UiState {
            sample_rate: 16_000,
            ..UiState::default()
        };
        assert_eq!(state.eq_bands.len(), 10);
        assert!(state.band_is_live(0), "62.5 Hz must survive anything");
        assert!(!state.band_is_live(8), "8640 Hz is past 8 kHz");
        assert!(!state.band_is_live(9), "16000 Hz is far past it");
        assert_eq!(state.dead_band_count(), 2);

        // And at a rate that can carry them, every band is live.
        state.sample_rate = 48_000;
        assert_eq!(state.dead_band_count(), 0);
    }

    #[test]
    fn the_music_effects_apply_only_to_a_playback_device() {
        let mut state = UiState::default();
        assert!(state.music_effects_apply());
        state.direction = DeviceDirection::Input;
        assert!(
            !state.music_effects_apply(),
            "reverberation and a bass lift are not what a voice wants"
        );
        // The power switch is a different question and is not answered by this one.
        assert!(state.controls_enabled());
    }

    fn state_with_presets(count: usize) -> UiState {
        UiState {
            presets: (0..count)
                .map(|i| PresetEntry {
                    name: format!("Preset {i}"),
                    factory: true,
                    modified: false,
                })
                .collect(),
            selected_preset: if count > 0 { Some(0) } else { None },
            ..UiState::default()
        }
    }

    #[test]
    fn the_preset_label_marks_unsaved_changes() {
        let mut state = state_with_presets(2);
        assert_eq!(state.preset_label(), "Preset 0");
        state.presets[0].modified = true;
        assert_eq!(state.preset_label(), "Preset 0*");
    }

    #[test]
    fn an_empty_preset_list_has_no_label_and_no_navigation() {
        let state = state_with_presets(0);
        assert_eq!(state.preset_label(), "");
        assert!(state.preset().is_none());
        assert!(state.next_preset().is_none());
        assert!(state.previous_preset().is_none());
    }

    #[test]
    fn a_single_preset_cannot_be_cycled() {
        let state = state_with_presets(1);
        assert!(state.next_preset().is_none());
        assert!(state.previous_preset().is_none());
    }

    #[test]
    fn preset_navigation_wraps_in_both_directions() {
        let mut state = state_with_presets(3);
        assert_eq!(state.next_preset(), Some(1));
        state.selected_preset = Some(2);
        assert_eq!(state.next_preset(), Some(0));
        assert_eq!(state.previous_preset(), Some(1));
        state.selected_preset = Some(0);
        assert_eq!(state.previous_preset(), Some(2));
    }

    #[test]
    fn the_power_state_gates_the_controls() {
        let mut state = UiState::default();
        assert!(state.controls_enabled());
        state.power = false;
        assert!(!state.controls_enabled());
    }

    #[test]
    fn effects_are_indexed_by_the_gui_enum_order() {
        let mut state = UiState::default();
        state.effects[Effect::Bass as usize] = 7.0;
        assert_eq!(state.effect(Effect::Bass), 7.0);
        assert_eq!(state.effect(Effect::Fidelity), 0.0);
    }

    fn device(name: &str, direction: DeviceDirection) -> AudioDevice {
        AudioDevice {
            id: 0,
            name: name.to_owned(),
            description: name.to_owned(),
            is_default: false,
            direction,
            form_factor: String::new(),
            is_virtual: false,
        }
    }

    fn two_lanes() -> UiState {
        UiState {
            devices: vec![
                device("speakers", DeviceDirection::Output),
                device("headphones", DeviceDirection::Output),
                device("microphone", DeviceDirection::Input),
            ],
            selected_output: Some(1),
            selected_input: Some(2),
            ..UiState::default()
        }
    }

    #[test]
    fn a_fresh_state_has_both_lanes_detached_and_edits_the_output() {
        let state = UiState::default();
        assert_eq!(state.selected_output, None);
        assert_eq!(state.selected_input, None);
        assert!(!state.output_enabled());
        assert!(!state.input_enabled());
        assert_eq!(state.direction, DeviceDirection::Output);
        assert!(state.notification.is_none() && state.notice_clock.is_none());
    }

    #[test]
    fn each_lane_keeps_its_own_device() {
        let state = two_lanes();
        assert_eq!(
            state
                .device_for(DeviceDirection::Output)
                .map(|d| d.name.as_str()),
            Some("headphones")
        );
        assert_eq!(
            state
                .device_for(DeviceDirection::Input)
                .map(|d| d.name.as_str()),
            Some("microphone")
        );
        assert!(state.output_enabled() && state.input_enabled());
        assert!(state.lane_enabled(DeviceDirection::Output));
        assert!(state.lane_enabled(DeviceDirection::Input));
    }

    #[test]
    fn the_selected_device_is_the_edit_directions() {
        let mut state = two_lanes();
        assert_eq!(state.selected_device(), Some(1));
        assert_eq!(state.device().map(|d| d.name.as_str()), Some("headphones"));
        state.direction = DeviceDirection::Input;
        assert_eq!(state.selected_device(), Some(2));
        assert_eq!(state.device().map(|d| d.name.as_str()), Some("microphone"));
    }

    #[test]
    fn detaching_one_lane_leaves_the_other_alone() {
        let mut state = two_lanes();
        state.set_selection(DeviceDirection::Input, None);
        assert!(!state.input_enabled());
        assert_eq!(state.selected_output, Some(1));
        state.set_selection(DeviceDirection::Output, None);
        assert!(!state.output_enabled());
        assert_eq!(state.selection(DeviceDirection::Output), None);
    }

    #[test]
    fn an_index_of_the_wrong_direction_is_not_a_lanes_device() {
        // A stale index after the list changed under it must not make a speaker the microphone.
        let state = UiState {
            selected_input: Some(0),
            ..two_lanes()
        };
        assert!(state.device_for(DeviceDirection::Input).is_none());
        let state = UiState {
            selected_output: Some(9),
            ..two_lanes()
        };
        assert!(state.device_for(DeviceDirection::Output).is_none());
    }

    #[test]
    fn the_select_and_detach_constructors_name_the_right_lane() {
        assert_eq!(
            UiAction::select(DeviceDirection::Output, 3),
            UiAction::SelectOutput(3)
        );
        assert_eq!(
            UiAction::select(DeviceDirection::Input, 4),
            UiAction::SelectInput(4)
        );
        assert_eq!(
            UiAction::detach(DeviceDirection::Output),
            UiAction::DetachOutput
        );
        assert_eq!(
            UiAction::detach(DeviceDirection::Input),
            UiAction::DetachInput
        );
    }

    #[test]
    fn a_notice_written_directly_is_stamped_on_first_sight_and_cleared_four_seconds_later() {
        let mut state = UiState {
            notification: Some("Preset: Rock".to_owned()),
            ..UiState::default()
        };
        let start = Instant::now();
        assert!(!state.expire_notification(start));
        assert!(
            state.notice_clock.is_some(),
            "the first poll starts the clock"
        );
        assert!(!state.expire_notification(start + Duration::from_millis(3_900)));
        assert!(state.notification.is_some());
        assert!(state.expire_notification(start + NOTICE_LIFETIME));
        assert!(state.notification.is_none());
        assert!(state.notice_clock.is_none());
    }

    #[test]
    fn a_notice_that_replaces_another_gets_a_clock_of_its_own() {
        let mut state = UiState::default();
        let start = Instant::now();
        state.notification = Some("first".to_owned());
        state.expire_notification(start);
        state.notification = Some("second".to_owned());
        // Nearly four seconds after the first: the second has only just appeared.
        let later = start + Duration::from_millis(3_900);
        assert!(!state.expire_notification(later));
        assert!(!state.expire_notification(later + Duration::from_millis(3_000)));
        assert_eq!(state.notification.as_deref(), Some("second"));
        assert!(state.expire_notification(later + NOTICE_LIFETIME));
    }

    #[test]
    fn notifying_the_same_text_again_restarts_its_clock() {
        let mut state = UiState::default();
        let first = Instant::now()
            .checked_sub(Duration::from_millis(3_500))
            .expect("the clock has run for a few seconds");
        state.notification = Some("Factory presets cannot be deleted".to_owned());
        state.notice_clock = Some(("Factory presets cannot be deleted".to_owned(), first));
        state.notify("Factory presets cannot be deleted");
        // The first notice's four seconds are up; the second's are not.
        assert!(!state.expire_notification(first + NOTICE_LIFETIME));
        assert!(state.notification.is_some());
        assert!(state.expire_notification(Instant::now() + NOTICE_LIFETIME));
    }

    #[test]
    fn notify_starts_the_clock_and_dismiss_stops_it() {
        let mut state = UiState::default();
        state.notify("Saved");
        assert_eq!(state.notification.as_deref(), Some("Saved"));
        assert_eq!(
            state.notice_clock.as_ref().map(|c| c.0.as_str()),
            Some("Saved")
        );
        state.dismiss_notification();
        assert!(state.notification.is_none() && state.notice_clock.is_none());
        // No notice, no clock: a poll with nothing up leaves nothing behind.
        state.notice_clock = Some(("stale".to_owned(), Instant::now()));
        assert!(!state.expire_notification(Instant::now()));
        assert!(state.notice_clock.is_none());
    }

    #[test]
    fn the_level_hover_text_says_the_device_is_lowered_for_a_program_playing_straight_to_it() {
        // Since 1.1.3 a levelled device is lowered, within about a twentieth of a second, as soon
        // as another program plays straight to it, and goes up again only after a time of
        // silence. The text read before clicking must not promise louder calls any more.
        assert!(!LEVEL_NOTE.contains("louder"), "{LEVEL_NOTE}");
        for part in [
            "lowers the device's volume",
            "within about a twentieth of a second",
            "only after a time of silence",
        ] {
            assert!(
                LEVEL_NOTE.contains(part),
                "{part:?} is missing from {LEVEL_NOTE}"
            );
        }
        // The refusal of Level itself, while another program plays straight to the device, stands.
        assert!(LEVEL_IN_USE.contains("would become much louder"));
    }

    #[test]
    fn responses_collect_actions_in_order() {
        let mut response = UiResponse::default();
        assert!(response.is_empty());
        response.push(UiAction::TogglePower);
        response.push(UiAction::SetEffect(Effect::Ambience, 5.0));
        assert!(response.contains(&UiAction::TogglePower));
        assert_eq!(response.actions.len(), 2);
        assert_eq!(
            response.actions[1],
            UiAction::SetEffect(Effect::Ambience, 5.0)
        );
    }

    #[test]
    fn appearance_gating_respects_windows_parity() {
        let mut state = UiState {
            visualizer_style: VisualizerStyle::Aurora,
            visualizer_intensity: 250,
            snow_animation: true,
            garland_animation: true,
            rainbow_wordmark: true,
            ..UiState::default()
        };
        assert_eq!(state.effective_visualizer_style(), VisualizerStyle::Aurora);
        assert_eq!(state.effective_visualizer_intensity(), 2.5);
        assert!(state.snow_active() && state.garland_active());
        assert!(state.rainbow_wordmark_active());

        // «Like the original FxSound LLC» = Interface gives the new appearance features way to the
        // original's palette, classic strip and plain logo.
        state.windows_parity = WindowsParity::Interface;
        assert_eq!(state.effective_visualizer_style(), VisualizerStyle::Classic);
        assert_eq!(state.effective_visualizer_intensity(), 1.0);
        assert!(!state.snow_active());
        assert!(!state.garland_active());
        assert!(!state.rainbow_wordmark_active());
        assert!(!state.ambient_effects_wanted());
        assert!(!state.ambient_motion_active(true));
    }

    #[test]
    fn ambient_motion_runs_only_with_sound_power_and_overlays_enabled() {
        let mut state = UiState {
            power: true,
            snow_animation: true,
            audio_active: false,
            ..UiState::default()
        };
        // Silent and settled: nothing moves and nothing may ask for frames for it.
        assert!(!state.ambient_motion_active(false));
        // Brief fade/tail after the sound stops, or sound flowing: motion.
        assert!(state.ambient_motion_active(true));
        state.audio_active = true;
        assert!(state.ambient_motion_active(false));
        // Power off stops it even with sound and tail.
        state.power = false;
        assert!(!state.ambient_motion_active(true));
        // No overlay enabled: never.
        state.power = true;
        state.snow_animation = false;
        assert!(!state.ambient_motion_active(true));

        // Rainbow alone follows the same rule.
        let rainbow = UiState {
            rainbow_wordmark: true,
            ..UiState::default()
        };
        assert!(rainbow.ambient_effects_wanted());
        assert!(!rainbow.ambient_motion_active(false));
        let playing = UiState {
            audio_active: true,
            ..rainbow
        };
        assert!(playing.ambient_motion_active(false));
    }

    #[test]
    fn ambient_motion_runs_without_sound_and_power_when_asked_to() {
        let snow = UiState {
            snow_animation: true,
            animate_without_sound: true,
            ..UiState::default()
        };
        let garland = UiState {
            garland_animation: true,
            animate_without_sound: true,
            ..UiState::default()
        };
        let rainbow = UiState {
            rainbow_wordmark: true,
            animate_without_sound: true,
            ..UiState::default()
        };
        for decorated in [snow, garland, rainbow] {
            for (power, audio_active) in [(true, false), (false, false), (false, true)] {
                let mut state = UiState {
                    power,
                    audio_active,
                    ..decorated.clone()
                };
                assert!(state.ambient_motion_active(false), "{power} {audio_active}");
                assert!(state.ambient_effects_lit());

                // Nobody looking: still, with sound or without.
                state.out_of_sight = true;
                assert!(!state.ambient_motion_active(true));
                state.power = true;
                state.audio_active = true;
                assert!(!state.ambient_motion_active(true));
                state.out_of_sight = false;

                // The original's look is stronger.
                state.windows_parity = WindowsParity::Interface;
                assert!(!state.ambient_motion_active(true));
            }
        }
        // With no decoration there is nothing to move.
        let plain = UiState {
            animate_without_sound: true,
            ..UiState::default()
        };
        assert!(!plain.ambient_motion_active(true));
    }

    #[test]
    fn the_decorations_are_dimmed_in_silence_only_while_they_follow_the_sound() {
        let mut state = UiState::default();
        assert!(!state.ambient_effects_lit());
        state.audio_active = true;
        assert!(state.ambient_effects_lit());
        state.power = false;
        assert!(!state.ambient_effects_lit());
    }
}
