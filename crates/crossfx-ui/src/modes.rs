//! What every view of the sound mode says (item 3.5; the selector design §7.2, §7.4, §7.9; the
//! driver design §4.1): the four entries' names, the reasons an entry cannot run, and the notices
//! N7, E3 and A9 the application raises. The Experimental pane's selector, the notices and the
//! tray read these, so that an entry and a reason read the same wherever they are shown.
//!
//! The English texts are the translation keys: [`Entry::label`] and [`Reason::label`] in
//! `crossfx-core`, and the constants here.

use crossfx_core::AudioMode;
use crossfx_core::audio_mode::{
    ApoFacts, Edition, Entry, ModeFacts, Reason, Resolution, Unavailable,
};
use crossfx_core::i18n::{tr, tr_args};

use crate::state::{NoticeLink, VB_CABLE_EXPLAINED};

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
                      Settings > Experimental > Audio mode.";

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
/// N4: the FxSound driver the effective entry ran on is gone (once per loss; in 1.1.0 on every
/// loss, D31). It offers no APO and no administrator prompt.
pub const N4: &str = "The FxSound driver is not installed. Run CrossFX's setup program (or change \
                      the .msi installation) and choose the FxSound driver, or choose another \
                      audio mode.";
/// N4's variant where CrossFX's record had the driver.
pub const N4_GONE: &str = "The FxSound driver CrossFX installed is gone, perhaps removed with the \
                           original FxSound. Run CrossFX's setup program (or change the .msi \
                           installation) and choose the FxSound driver, or choose another audio \
                           mode.";
/// N4's exit-30 variant (R11's loss: the driver CrossFX's setup installed with "restart pending"
/// and no working FxSound driver since that restart; answers fix round 3, V2-5). Never with N5.
pub const N4_AFTER_RESTART: &str = "The FxSound driver installed by CrossFX's setup did not start \
                                    after the restart. Run CrossFX's setup program again (or \
                                    change the .msi installation) and choose the FxSound driver, \
                                    or choose another audio mode.";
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
/// N6's hint, after the engine's own sentence (`crossfx_audio::ORIGINAL_FXSOUND_RUNNING`): CrossFX
/// never touches the original's settings or its start-up entry (O2).
pub const N6_HINT: &str = "To keep it from starting with Windows, turn that off in the original \
                           FxSound's own settings.";
/// N8: another program processes the FxSound device's sound (the fight guard, or a known
/// processor), so the output lane stood aside.
pub const N8: &str = "Another program uses the FxSound driver's device and processes its sound, so \
                      CrossFX has stepped aside.";
/// N9: CrossFX in another user's session holds the lane, or this session is not the console's.
pub const N9: &str = "CrossFX in another user's session is using the virtual device, so CrossFX \
                      has stepped aside here.";
/// N10: a probable other processor; `%s` the program, then the FxSound device's name.
pub const N10: &str = "%s may also be processing the sound of “%s”. If it is, CrossFX can step \
                       aside for it so that nothing is processed twice.";
/// N11: the instance the crash guard started again after a crash (D30, item 18.4).
pub const N11: &str = "CrossFX was restarted after an unexpected stop.";

/// The status line's word for a lane stopped by the exclusive-mode latch (the selector design
/// §7.2's string; the driver design supplies the fact): the selector's status line and the tray's
/// tooltip.
pub const STOPPED_EXCLUSIVE: &str = "Stopped: the device is in exclusive use";
/// The status line's word for a lane that stands aside for another user's CrossFX (§7.2).
pub const STOPPED_OTHER_SESSION: &str = "Stopped: another user's CrossFX uses it";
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
    /// The notice's text, translated.
    #[must_use]
    pub fn text(self) -> String {
        match self {
            Self::NotInstalled => tr(N4),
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

/// N10 for the program `name` and the FxSound device `device`.
#[must_use]
pub fn n10(name: &str, device: &str) -> String {
    tr_args(N10, &[name, device])
}

/// `entry`'s name, translated.
#[must_use]
pub fn entry_label(entry: Entry) -> String {
    tr(entry.label())
}

/// `reason`'s label, translated, with its number where it has one ("Not working (code 52)").
#[must_use]
pub fn reason_label(reason: Reason) -> String {
    let number = reason.number().map(|n| n.to_string()).unwrap_or_default();
    tr_args(reason.label(), &[number.as_str()])
}

/// Notice N7 for `unavailable`, with `effective` the entry CrossFX runs instead.
#[must_use]
pub fn n7(unavailable: Unavailable, effective: Entry) -> String {
    let chosen = entry_label(unavailable.entry);
    let instead = entry_label(effective);
    let reason = reason_label(unavailable.reason);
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
/// installer that carried the driver (`FxvadBundled = 1`), and the original FxSound not installed
/// (the selector design §7.9). Smart App Control, which the design lists too, is no fact 1.1.0
/// reads: it blocks an unsigned setup, which the E3 link only downloads.
#[must_use]
pub const fn e3_offers_the_driver(facts: &ModeFacts) -> bool {
    let driver = &facts.crossfx_driver;
    !driver.arm64
        && driver.bundled
        && !driver.original_installed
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
pub const AUDIO_MODE_HEADING: &str = "Audio mode";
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
const CAPTION_NEEDS: &str = "Needs";
const CAPTION_WINDOWS_10: &str = "Windows 10";
const CAPTION_APP_PRESETS: &str = "App presets";
const CAPTION_UNPROCESSED: &str = "Plays unprocessed";
const CAPTION_DEFAULT_DEVICE: &str = "Default device";
const CAPTION_ORIGINAL: &str = "The original FxSound";

// Entry 1 («APO») in 1.1.0 (§7.0): only what the owner's decisions already fix. «CrossFX 1.2»
// is the owner's answer to §18 item 32 (O26, AGENTS.md §3.5): the same text in every table.
const APO_NEEDS: &str = "CrossFX 1.2";
const APO_WINDOWS_10: &str = "No, Windows 11 only";
const APO_KNOWN_WHEN_IT_SHIPS: &str = "Known when it ships";
const APO_DEFAULT_DEVICE: &str = "Stays your device";
const APO_ORIGINAL: &str = "CrossFX pauses while it runs";
/// Entry 1's Details dialog in 1.1.0: one paragraph, naming «CrossFX 1.2» (§7.0).
pub const APO_DETAILS: &str = "CrossFX's own effect in Windows' audio engine (APO) is in \
                               development for CrossFX 1.2. It will run on Windows 11 and, for \
                               the sound output, need neither a driver nor a virtual cable. \
                               Until then CrossFX uses the FxSound driver or a virtual cable.";

// Entry 2, the virtual cable (§7.3): short values and long forms.
const CABLE_NEEDS: &str = "A virtual cable, e.g. VB-CABLE";
const CABLE_NEEDS_LONG: &str = "VB-CABLE or another virtual cable that you install";
const CABLE_UNPROCESSED: &str = "Calls, exclusive sound and more";
const CABLE_UNPROCESSED_LONG: &str = "Apps sent to their own device, calls on the communications \
                                      device, exclusive-mode sound";
const CABLE_DEFAULT_DEVICE: &str = "The cable, while processing";
const CABLE_DEFAULT_DEVICE_LONG: &str = "The cable while CrossFX processes, given back when it \
                                         stops";
const CABLE_MICROPHONE: &str = "Needs a second cable";
const CABLE_MICROPHONE_LONG: &str =
    "Needs a second virtual cable; echo cancellation as in the other modes";
const CABLE_ORIGINAL: &str = "CrossFX steps aside";
const CABLE_ORIGINAL_LONG: &str = "CrossFX steps aside while it runs";

/// The App presets line of entries 2 to 4: item 3.6 (presets for applications on Windows) is
/// 1.2.0's, so none of them has presets in this version (K20).
const NOT_IN_THIS_VERSION: &str = "Not in this version";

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
            Self::AppPresets => tr(CAPTION_APP_PRESETS),
            Self::Unprocessed => tr(CAPTION_UNPROCESSED),
            Self::DefaultDevice => tr(CAPTION_DEFAULT_DEVICE),
            Self::Microphone => tr("Microphone"),
            Self::Original => tr(CAPTION_ORIGINAL),
        }
    }
}

/// `entry`'s short value of `line`, translated: one line of the panel, in every language (§7.1).
///
/// Entries 3 and 4 have the strings they share with the cable — Windows 10, the App presets line
/// and what plays unprocessed (the lane modes treat the same streams alike) — and nothing else
/// yet: the rest of their values are the driver design's §4.1, and arrive with its pane (W6).
#[must_use]
pub fn value(entry: Entry, line: Line) -> Option<String> {
    match (entry, line) {
        (Entry::Apo, Line::Needs) => Some(tr(APO_NEEDS)),
        (Entry::Apo, Line::Windows10) => Some(tr(APO_WINDOWS_10)),
        (Entry::Apo, Line::AppPresets) => Some(tr("No")),
        (Entry::Apo, Line::Unprocessed | Line::Microphone) => Some(tr(APO_KNOWN_WHEN_IT_SHIPS)),
        (Entry::Apo, Line::DefaultDevice) => Some(tr(APO_DEFAULT_DEVICE)),
        (Entry::Apo, Line::Original) => Some(tr(APO_ORIGINAL)),
        (Entry::Cable, Line::Needs) => Some(tr(CABLE_NEEDS)),
        (Entry::Cable, Line::DefaultDevice) => Some(tr(CABLE_DEFAULT_DEVICE)),
        (Entry::Cable, Line::Microphone) => Some(tr(CABLE_MICROPHONE)),
        (Entry::Cable, Line::Original) => Some(tr(CABLE_ORIGINAL)),
        (_, Line::Windows10) => Some(tr("Yes")),
        (_, Line::AppPresets) => Some(tr(NOT_IN_THIS_VERSION)),
        (_, Line::Unprocessed) => Some(tr(CABLE_UNPROCESSED)),
        (Entry::FxsoundCrossfx | Entry::FxsoundOther, _) => None,
    }
}

/// `entry`'s long form of `line` for the Details dialog, translated; `None` where the short value
/// says it all (entry 1 has its one paragraph instead, [`APO_DETAILS`]).
#[must_use]
pub fn long_form(entry: Entry, line: Line) -> Option<String> {
    match (entry, line) {
        (Entry::Cable, Line::Needs) => Some(tr(CABLE_NEEDS_LONG)),
        (Entry::Cable, Line::Unprocessed) => Some(tr(CABLE_UNPROCESSED_LONG)),
        (Entry::Cable, Line::DefaultDevice) => Some(tr(CABLE_DEFAULT_DEVICE_LONG)),
        (Entry::Cable, Line::Microphone) => Some(tr(CABLE_MICROPHONE_LONG)),
        (Entry::Cable, Line::Original) => Some(tr(CABLE_ORIGINAL_LONG)),
        _ => None,
    }
}

/// What stops the effective entry's lane, in the status line's words (§7.2): the same words the
/// tray's tooltip carries. The application works it out from the engine's facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Halt {
    /// The lane is held in exclusive mode by another application (the driver design §4.6).
    ExclusiveUse,
    /// CrossFX in another user's session has the lane, or this session is not the console's
    /// (§4.7).
    OtherSession,
    /// The original FxSound runs, and the lane waits for it (§4.7).
    WaitingForTheOriginal,
}

impl Halt {
    /// The status line's words for it, translated.
    #[must_use]
    pub fn label(self) -> String {
        match self {
            Self::ExclusiveUse => tr(STOPPED_EXCLUSIVE),
            Self::OtherSession => tr(STOPPED_OTHER_SESSION),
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
}

impl ModesPane {
    /// Why `entry` cannot run, or `None` while it can — and while nothing is known: entry 1 is
    /// never available in 1.1.0 (`in_development`, §7.0), which needs no facts to say; the others
    /// are the resolver's to judge.
    #[must_use]
    pub fn reason(&self, entry: Entry) -> Option<Reason> {
        match &self.resolution {
            Some(resolution) => resolution.status(entry).reason,
            None if entry == Entry::Apo => ApoFacts::default().reason(),
            None => None,
        }
    }

    /// Whether a click, Space or Enter on `entry`'s row chooses it. Entry 1 never does in 1.1.0
    /// (§7.0); entry 2 always does (§7.4: with no cable the choice is kept, and `no_cable` says
    /// why it cannot run); entries 3 and 4 when they can run (the driver design §4.1, "enabled
    /// when").
    #[must_use]
    pub fn selectable(&self, entry: Entry) -> bool {
        entry == Entry::Cable || self.reason(entry).is_none()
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
    /// there to be fixed).
    #[must_use]
    pub fn panel_entry(&self, chosen: &AudioMode, hovered: Option<Entry>) -> Entry {
        hovered
            .or_else(|| self.selected(chosen))
            .or_else(|| chosen.chosen().entry())
            .unwrap_or(Entry::Cable)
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
            return Some(reason_label(reason));
        }
        if let Some(halt) = self.halt {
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

    /// `entry`'s action button, if its current state has one (§7.3, "Buttons"): "Get VB-CABLE…"
    /// for the cable while none is installed. `cable_missing` is the application's own read of the
    /// cable, which stands in until the engine has resolved. The driver entries' are the driver
    /// design's (W6).
    #[must_use]
    pub fn action(&self, entry: Entry, cable_missing: bool) -> Option<NoticeLink> {
        let no_cable = match &self.resolution {
            Some(_) => self.reason(Entry::Cable) == Some(Reason::NoCable),
            None => cable_missing,
        };
        (entry == Entry::Cable && no_cable).then_some(NoticeLink::VbCable)
    }
}

/// One paragraph of a Details dialog, with the caption it answers where it has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailsBlock {
    /// The caption over it: a panel line's, or a reason's label.
    pub caption: Option<String>,
    /// The text, wrapped in the dialog.
    pub text: String,
}

/// What a Details dialog shows (§7.0, §7.3): scrollable and wrapped, with room for every long
/// form. Entries 3 and 4's is the driver design's «Драйвер FxSound» (W6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeDetails {
    /// The window's title, translated.
    pub title: String,
    /// A heading line under the title: the entry's name.
    pub heading: Option<String>,
    /// The paragraphs, top to bottom.
    pub blocks: Vec<DetailsBlock>,
}

/// `entry`'s Details dialog on `pane`, or `None` where it has none yet. Entry 1's is its one
/// paragraph (§7.0); entry 2's is its long forms, and while no cable is installed what VB-CABLE
/// is and that CrossFX does not install it (the reason's remedy).
#[must_use]
pub fn details(entry: Entry, pane: &ModesPane) -> Option<ModeDetails> {
    let title = tr(DETAILS_TITLE);
    let heading = Some(entry_label(entry));
    match entry {
        Entry::Apo => Some(ModeDetails {
            title,
            heading,
            blocks: vec![DetailsBlock {
                caption: None,
                text: tr(APO_DETAILS),
            }],
        }),
        Entry::Cable => {
            let mut blocks: Vec<DetailsBlock> = Line::ALL
                .into_iter()
                .filter_map(|line| {
                    Some(DetailsBlock {
                        caption: Some(line.caption()),
                        text: long_form(entry, line)?,
                    })
                })
                .collect();
            if let Some(reason) = pane.reason(entry) {
                blocks.insert(
                    0,
                    DetailsBlock {
                        caption: Some(reason_label(reason)),
                        text: tr(VB_CABLE_EXPLAINED),
                    },
                );
            }
            Some(ModeDetails {
                title,
                heading,
                blocks,
            })
        }
        Entry::FxsoundCrossfx | Entry::FxsoundOther => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossfx_core::audio_mode::{CrossfxDriverFacts, Entry, Reason, Unavailable};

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
             cable”. To go back, choose it in Settings > Experimental > Audio mode."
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
        assert!(e3_offers_the_driver(&offerable));
        let msi = ModeFacts {
            crossfx_driver: CrossfxDriverFacts {
                edition: Edition::Msi,
                ..offerable.crossfx_driver
            },
            ..offerable
        };
        assert!(e3_offers_the_driver(&msi));
        let not = |change: fn(&mut CrossfxDriverFacts)| {
            let mut facts = offerable;
            change(&mut facts.crossfx_driver);
            e3_offers_the_driver(&facts)
        };
        assert!(!not(|d| d.arm64 = true), "ARM64");
        assert!(!not(|d| d.edition = Edition::Zip), "the .zip");
        assert!(
            !not(|d| d.original_installed = true),
            "the original installed"
        );
        assert!(!not(|d| d.bundled = false), "FxvadBundled = 0");
        assert!(!e3_offers_the_driver(&ModeFacts::default()));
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
        // Before the engine has said, APO is known to be in development, nothing else is.
        let unknown = ModesPane::default();
        assert_eq!(unknown.reason(Entry::Apo), Some(Reason::InDevelopment));
        for entry in [Entry::Cable, Entry::FxsoundCrossfx, Entry::FxsoundOther] {
            assert_eq!(unknown.reason(entry), None, "{entry}");
            assert!(unknown.selectable(entry), "{entry}");
        }
        assert!(!unknown.selectable(Entry::Apo));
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
        // Nothing runs: no radio is on; the panel is for the choice, or else for the cable.
        let none = pane(&apo, &pc(false, false), None);
        assert_eq!(none.selected(&apo), None);
        assert_eq!(none.panel_entry(&apo, None), Entry::Apo);
        let none_auto = pane(&auto, &pc(false, false), None);
        assert_eq!(none_auto.panel_entry(&auto, None), Entry::Cable);
        // Before the engine has said: the user's own pick where it can run.
        let unknown = ModesPane::default();
        assert_eq!(unknown.selected(&AudioMode::Cable), Some(Entry::Cable));
        assert_eq!(unknown.selected(&AudioMode::Apo), None);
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
            Some("In development")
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
    fn the_cable_has_get_vb_cable_while_none_is_installed_and_no_other_entry_has_a_button_yet() {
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
        for entry in [Entry::Apo, Entry::FxsoundCrossfx, Entry::FxsoundOther] {
            assert_eq!(without.action(entry, true), None, "{entry}");
        }
    }

    #[test]
    fn entries_one_and_two_have_all_seven_values_and_entry_two_five_long_forms() {
        for entry in [Entry::Apo, Entry::Cable] {
            for line in Line::ALL {
                let value = value(entry, line).unwrap_or_else(|| panic!("{entry} {line:?}"));
                assert!(!value.is_empty() && !value.contains("%s"), "{value:?}");
            }
        }
        assert_eq!(
            Line::ALL
                .into_iter()
                .filter(|&line| long_form(Entry::Cable, line).is_some())
                .count(),
            5
        );
        for line in Line::ALL {
            assert_eq!(long_form(Entry::Apo, line), None);
        }
        // The values entry 1's owner decisions fix (§7.0), word for word.
        let apo = |line| value(Entry::Apo, line).unwrap();
        assert_eq!(apo(Line::Needs), "CrossFX 1.2");
        assert_eq!(apo(Line::Windows10), "No, Windows 11 only");
        assert_eq!(apo(Line::AppPresets), "No");
        assert_eq!(apo(Line::Unprocessed), "Known when it ships");
        assert_eq!(apo(Line::DefaultDevice), "Stays your device");
        assert_eq!(apo(Line::Microphone), "Known when it ships");
        assert_eq!(apo(Line::Original), "CrossFX pauses while it runs");
        // Entry 2's: the cable has presets for applications in no version yet (item 3.6 is 1.2.0).
        let cable = |line| value(Entry::Cable, line).unwrap();
        assert_eq!(cable(Line::Windows10), "Yes");
        assert_eq!(cable(Line::AppPresets), "Not in this version");
        assert_eq!(cable(Line::Microphone), "Needs a second cable");
        // Entries 3 and 4 share what the lane modes treat alike, and nothing else yet.
        for entry in [Entry::FxsoundCrossfx, Entry::FxsoundOther] {
            assert_eq!(value(entry, Line::Windows10).as_deref(), Some("Yes"));
            assert_eq!(
                value(entry, Line::AppPresets).as_deref(),
                Some("Not in this version")
            );
            assert_eq!(
                value(entry, Line::Unprocessed),
                value(Entry::Cable, Line::Unprocessed)
            );
        }
        assert_eq!(Line::Microphone.caption(), "Microphone");
    }

    #[test]
    fn the_details_dialogs_of_entries_one_and_two_say_what_the_design_says() {
        let auto = AudioMode::Auto;
        // Entry 1: its one paragraph, which names «CrossFX 1.2» (O26).
        let pane_ = pane(&auto, &pc(true, false), None);
        let apo = details(Entry::Apo, &pane_).expect("entry 1 has a dialog");
        assert_eq!(apo.title, "Audio mode details");
        assert_eq!(apo.heading.as_deref(), Some("APO"));
        assert_eq!(apo.blocks.len(), 1);
        assert_eq!(apo.blocks[0].caption, None);
        assert!(apo.blocks[0].text.contains("CrossFX 1.2"));
        assert!(apo.blocks[0].text.contains("in development"));
        // Entry 2: the five long forms, each under its caption.
        let cable = details(Entry::Cable, &pane_).expect("entry 2 has a dialog");
        let captions: Vec<_> = cable
            .blocks
            .iter()
            .map(|block| block.caption.clone().unwrap())
            .collect();
        assert_eq!(
            captions,
            [
                "Needs",
                "Plays unprocessed",
                "Default device",
                "Microphone",
                "The original FxSound"
            ]
        );
        // With none installed, it opens with what VB-CABLE is and that CrossFX installs none.
        let without = pane(&auto, &pc(false, false), None);
        let cable = details(Entry::Cable, &without).unwrap();
        assert_eq!(cable.blocks.len(), 6);
        assert_eq!(
            cable.blocks[0].caption.as_deref(),
            Some("No virtual cable installed")
        );
        assert_eq!(cable.blocks[0].text, VB_CABLE_EXPLAINED);
    }
}
