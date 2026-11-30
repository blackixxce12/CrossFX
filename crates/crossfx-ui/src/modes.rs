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
