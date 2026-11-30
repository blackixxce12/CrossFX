//! What every view of the sound mode says (item 3.5; the selector design §7.2, §7.4, §7.9; the
//! driver design §4.1): the four entries' names, the reasons an entry cannot run, and the notices
//! N7, E3 and A9 the application raises. The Experimental pane's selector, the notices and the
//! tray read these, so that an entry and a reason read the same wherever they are shown.
//!
//! The English texts are the translation keys: [`Entry::label`] and [`Reason::label`] in
//! `crossfx-core`, and the constants here.

use crossfx_core::audio_mode::{Edition, Entry, ModeFacts, Reason, Unavailable};
use crossfx_core::i18n::{tr, tr_args};

use crate::state::NoticeLink;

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
}
