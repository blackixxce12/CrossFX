//! The resolver's table (the selector design's T-A5 in its 1.1.0 rows, §7.0) and notice A9's
//! decision (T-A6's A9 rows, D34).

use super::*;

/// The facts with CrossFX's own driver working, another's working and a cable present: every
/// entry but the APO can run.
fn everything() -> ModeFacts {
    ModeFacts {
        apo: ApoFacts::NotShipped,
        crossfx_driver: CrossfxDriverFacts {
            devnode: Some(DriverState::Working),
            edition: Edition::Setup,
            bundled: true,
            recorded: true,
            ..CrossfxDriverFacts::default()
        },
        other_driver: Some(DriverState::Working),
        other_kind: Some(crate::fxvad::DriverKind::Fxvad),
        cable: true,
        microphone_cables: 0,
        outside_console: false,
    }
}

/// `facts` without CrossFX's own driver: a setup install whose task was not chosen.
fn without_crossfx_driver(facts: ModeFacts) -> ModeFacts {
    ModeFacts {
        crossfx_driver: CrossfxDriverFacts {
            devnode: None,
            recorded: false,
            ..facts.crossfx_driver
        },
        ..facts
    }
}

fn without_other_driver(facts: ModeFacts) -> ModeFacts {
    ModeFacts {
        other_driver: None,
        ..facts
    }
}

fn without_cable(facts: ModeFacts) -> ModeFacts {
    ModeFacts {
        cable: false,
        ..facts
    }
}

/// The four precedence rows of 1.1.0, as (facts, what `auto` runs).
fn precedence_rows() -> Vec<(ModeFacts, Option<Entry>)> {
    let only_other = without_crossfx_driver(everything());
    let only_cable = without_other_driver(only_other);
    vec![
        (everything(), Some(Entry::FxsoundCrossfx)),
        (only_other, Some(Entry::FxsoundOther)),
        (only_cable, Some(Entry::Cable)),
        (without_cable(only_cable), None),
    ]
}

/// Every combination of the three lanes' facts, with each driver also disabled, broken and held
/// elsewhere: the rows every assertion that must hold "in every row" runs over.
fn every_row() -> Vec<ModeFacts> {
    let states = [
        None,
        Some(DriverState::Working),
        Some(DriverState::HeldElsewhere),
        Some(DriverState::DisabledDevice),
        Some(DriverState::DisabledEndpoint),
        Some(DriverState::Problem(52)),
        Some(DriverState::NoEndpoint),
    ];
    let mut rows = Vec::new();
    for crossfx in states {
        for other in states {
            for cable in [false, true] {
                rows.push(ModeFacts {
                    crossfx_driver: CrossfxDriverFacts {
                        devnode: crossfx,
                        ..everything().crossfx_driver
                    },
                    other_driver: other,
                    cable,
                    ..everything()
                });
            }
        }
    }
    rows
}

#[test]
fn auto_takes_crossfx_s_driver_then_another_then_the_cable_then_nothing() {
    for (facts, expected) in precedence_rows() {
        let resolution = resolve(&AudioMode::Auto, &facts);
        assert_eq!(resolution.effective, expected, "{facts:?}");
        assert_eq!(resolution.unavailable, None, "auto is never unavailable");
        assert_eq!(resolution.chosen, AudioMode::Auto);
    }
}

#[test]
fn the_apo_is_shown_in_development_and_never_available_never_offered() {
    for facts in every_row() {
        for chosen in AudioMode::KNOWN {
            let resolution = resolve(&chosen, &facts);
            assert_eq!(
                resolution.status(Entry::Apo),
                EntryStatus {
                    entry: Entry::Apo,
                    reason: Some(Reason::InDevelopment),
                },
                "entry 1 reads in_development first, whatever else holds"
            );
            assert!(!resolution.status(Entry::Apo).available());
            assert_ne!(
                resolution.effective,
                Some(Entry::Apo),
                "{chosen} on {facts:?}"
            );
            assert!(!resolution.apo_offer, "apo_offer never holds in 1.1.0");
        }
    }
}

#[test]
fn an_explicit_apo_runs_as_auto_without_it_with_n7_and_stays_chosen() {
    for (facts, expected) in precedence_rows() {
        let resolution = resolve(&AudioMode::Apo, &facts);
        assert_eq!(resolution.effective, expected, "{facts:?}");
        assert_eq!(
            resolution.unavailable,
            Some(Unavailable {
                entry: Entry::Apo,
                reason: Reason::InDevelopment,
            })
        );
        assert_eq!(resolution.chosen, AudioMode::Apo, "the choice stays saved");
    }
}

#[test]
fn an_explicit_entry_that_can_run_runs_whatever_auto_would_take() {
    let facts = everything();
    for entry in [Entry::Cable, Entry::FxsoundCrossfx, Entry::FxsoundOther] {
        let resolution = resolve(&entry.mode(), &facts);
        assert_eq!(resolution.effective, Some(entry));
        assert_eq!(resolution.unavailable, None);
    }
}

#[test]
fn an_explicit_entry_that_cannot_run_falls_back_to_auto_with_its_reason() {
    // CrossFX's driver chosen while it is disabled: the other driver runs, and N7 says why.
    let mut facts = everything();
    facts.crossfx_driver.devnode = Some(DriverState::DisabledDevice);
    let resolution = resolve(&AudioMode::FxsoundCrossfx, &facts);
    assert_eq!(resolution.effective, Some(Entry::FxsoundOther));
    assert_eq!(
        resolution.unavailable,
        Some(Unavailable {
            entry: Entry::FxsoundCrossfx,
            reason: Reason::DisabledDevice,
        })
    );
    assert_eq!(resolution.chosen, AudioMode::FxsoundCrossfx);

    // The other driver chosen with none present: CrossFX's own runs.
    let facts = without_other_driver(everything());
    let resolution = resolve(&AudioMode::FxsoundOther, &facts);
    assert_eq!(resolution.effective, Some(Entry::FxsoundCrossfx));
    assert_eq!(
        resolution.unavailable.map(|unavailable| unavailable.reason),
        Some(Reason::NoDriver)
    );

    // The cable chosen with none installed: the drivers' precedence.
    let resolution = resolve(&AudioMode::Cable, &without_cable(everything()));
    assert_eq!(resolution.effective, Some(Entry::FxsoundCrossfx));
    assert_eq!(
        resolution.unavailable.map(|unavailable| unavailable.reason),
        Some(Reason::NoCable)
    );

    // Nothing at all: none (E3), with N7 for the choice.
    let nothing = without_cable(without_other_driver(without_crossfx_driver(everything())));
    let resolution = resolve(&AudioMode::FxsoundOther, &nothing);
    assert_eq!(resolution.effective, None);
    assert_eq!(
        resolution.unavailable.map(|unavailable| unavailable.entry),
        Some(Entry::FxsoundOther)
    );
}

#[test]
fn a_driver_held_by_another_session_disabled_or_broken_counts_as_absent() {
    for state in [
        DriverState::HeldElsewhere,
        DriverState::DisabledDevice,
        DriverState::DisabledEndpoint,
        DriverState::Problem(39),
        DriverState::NoEndpoint,
    ] {
        let mut facts = everything();
        facts.crossfx_driver.devnode = Some(state);
        assert_eq!(
            resolve(&AudioMode::Auto, &facts).effective,
            Some(Entry::FxsoundOther),
            "CrossFX's driver {state:?}"
        );
        facts.other_driver = Some(state);
        assert_eq!(
            resolve(&AudioMode::Auto, &facts).effective,
            Some(Entry::Cable),
            "both drivers {state:?}"
        );
        let status = resolve(&AudioMode::Auto, &facts).status(Entry::FxsoundOther);
        assert_eq!(status.reason, state.reason());
    }
    let mut facts = everything();
    facts.crossfx_driver.devnode = Some(DriverState::HeldElsewhere);
    assert_eq!(
        resolve(&AudioMode::Auto, &facts)
            .status(Entry::FxsoundCrossfx)
            .reason,
        Some(Reason::OtherSession)
    );
}

#[test]
fn a_value_this_version_does_not_know_runs_as_auto_and_is_kept() {
    let later = AudioMode::Other("hardware-offload".to_owned());
    for (facts, expected) in precedence_rows() {
        let resolution = resolve(&later, &facts);
        assert_eq!(resolution.effective, expected);
        assert_eq!(
            resolution.unavailable, None,
            "no N7: nothing known was chosen"
        );
        assert_eq!(resolution.chosen, later, "kept verbatim");
    }
}

#[test]
fn the_entries_are_listed_in_the_owner_s_order_and_the_cable_says_when_there_is_none() {
    let resolution = resolve(&AudioMode::Auto, &without_cable(everything()));
    let order: Vec<Entry> = resolution
        .entries
        .iter()
        .map(|status| status.entry)
        .collect();
    assert_eq!(order, Entry::ALL);
    assert_eq!(
        order.iter().map(|entry| entry.key()).collect::<Vec<_>>(),
        ["apo", "cable", "fxsound-crossfx", "fxsound-other"]
    );
    assert_eq!(
        resolution.status(Entry::Cable).reason,
        Some(Reason::NoCable)
    );
    for entry in Entry::ALL {
        assert_eq!(entry.mode().entry(), Some(entry));
    }
    assert_eq!(AudioMode::Auto.entry(), None);
    assert_eq!(AudioMode::Other("x".to_owned()).entry(), None);
}

/// A change made to entry 3's facts, for a row of the reasons' table.
type Change = fn(&mut CrossfxDriverFacts);

#[test]
fn crossfx_s_driver_gives_the_most_specific_reason_first() {
    let absent = |change: Change| {
        let mut facts = CrossfxDriverFacts {
            edition: Edition::Setup,
            bundled: true,
            ..CrossfxDriverFacts::default()
        };
        change(&mut facts);
        facts.reason()
    };
    let rows: [(Change, Reason); 11] = [
        (|_| {}, Reason::NotInstalled),
        (
            |f| {
                f.original_installed = true;
                f.arm64 = true;
                f.install_failed = Some(12);
            },
            Reason::OriginalInstalled,
        ),
        (
            |f| {
                f.arm64 = true;
                f.install_failed = Some(12);
            },
            Reason::Arm64,
        ),
        (
            |f| {
                f.install_failed = Some(21);
                f.recorded = true;
            },
            Reason::InstallFailed(21),
        ),
        (|f| f.edition = Edition::Msi, Reason::MsiFeatureOff),
        (|f| f.bundled = false, Reason::NoDriverInSetup),
        (
            |f| {
                f.edition = Edition::Msi;
                f.bundled = false;
                f.recorded = true;
            },
            Reason::NoDriverInSetup,
        ),
        (
            |f| {
                f.edition = Edition::Zip;
                f.recorded = true;
            },
            Reason::ZipEdition,
        ),
        (|f| f.recorded = true, Reason::Removed),
        (
            |f| {
                f.edition = Edition::Msi;
                f.recorded = true;
            },
            Reason::Removed,
        ),
        (
            |f| {
                f.devnode = Some(DriverState::Problem(10));
                f.install_failed = Some(20);
            },
            Reason::InstallFailed(20),
        ),
    ];
    for (change, expected) in rows {
        assert_eq!(absent(change), Some(expected));
    }
    // A devnode present tells its own state; the original installed beside it is no reason then.
    let present = |state| CrossfxDriverFacts {
        devnode: Some(state),
        original_installed: true,
        ..CrossfxDriverFacts::default()
    };
    assert_eq!(present(DriverState::Working).reason(), None);
    assert_eq!(
        present(DriverState::HeldElsewhere).reason(),
        Some(Reason::OtherSession)
    );
    assert_eq!(
        present(DriverState::DisabledEndpoint).reason(),
        Some(Reason::DisabledEndpoint)
    );
    assert_eq!(
        present(DriverState::Problem(28)).reason(),
        Some(Reason::ProblemCode(28))
    );
    // Held elsewhere works: a failed later install does not hide that.
    let held = CrossfxDriverFacts {
        install_failed: Some(13),
        ..present(DriverState::HeldElsewhere)
    };
    assert_eq!(held.reason(), Some(Reason::OtherSession));
}

/// K3's "no endpoint" state and the exit-30 restart (review pa1): a devnode that is there is never
/// told as removed or not installed, and while the install's restart is pending neither is a driver
/// that has no devnode yet.
#[test]
fn a_driver_waiting_for_its_restart_or_without_an_endpoint_is_never_removed_or_not_installed() {
    let installed = CrossfxDriverFacts {
        edition: Edition::Setup,
        bundled: true,
        recorded: true,
        ..CrossfxDriverFacts::default()
    };
    // Exit 30, no boot since: the devnode present without its endpoint, or not there yet.
    let pending = CrossfxDriverFacts {
        restart_pending: true,
        ..installed
    };
    for devnode in [Some(DriverState::NoEndpoint), None] {
        let facts = CrossfxDriverFacts { devnode, ..pending };
        assert_eq!(facts.reason(), Some(Reason::RestartPending), "{devnode:?}");
        let without_record = CrossfxDriverFacts {
            recorded: false,
            ..facts
        };
        assert_eq!(
            without_record.reason(),
            Some(Reason::RestartPending),
            "{devnode:?}"
        );
    }
    // A problem code tells itself, restart or not.
    let broken = CrossfxDriverFacts {
        devnode: Some(DriverState::Problem(14)),
        ..pending
    };
    assert_eq!(broken.reason(), Some(Reason::ProblemCode(14)));
    // After the boot: no endpoint is its own state, not "removed".
    let after = CrossfxDriverFacts {
        devnode: Some(DriverState::NoEndpoint),
        ..installed
    };
    assert_eq!(after.reason(), Some(Reason::NoEndpoint));
    let failed = CrossfxDriverFacts {
        install_failed: Some(20),
        ..after
    };
    assert_eq!(failed.reason(), Some(Reason::InstallFailed(20)));
    // It never runs: `auto` takes the cable.
    let mut facts = without_other_driver(everything());
    facts.crossfx_driver = pending;
    facts.crossfx_driver.devnode = Some(DriverState::NoEndpoint);
    let resolution = resolve(&AudioMode::FxsoundCrossfx, &facts);
    assert_eq!(resolution.effective, Some(Entry::Cable));
    assert_eq!(
        resolution.unavailable.map(|unavailable| unavailable.reason),
        Some(Reason::RestartPending)
    );
    // Entry 4's devnode without an endpoint reads the same state.
    facts.other_driver = Some(DriverState::NoEndpoint);
    assert_eq!(facts.reason(Entry::FxsoundOther), Some(Reason::NoEndpoint));
}

#[test]
fn the_reason_codes_are_the_designs() {
    let codes = [
        (Reason::InDevelopment, "in_development"),
        (Reason::NoCable, "no_cable"),
        (Reason::OriginalInstalled, "original_installed"),
        (Reason::Arm64, "arm64"),
        (Reason::InstallFailed(12), "install_failed"),
        (Reason::NotInstalled, "not_installed"),
        (Reason::MsiFeatureOff, "msi_feature_off"),
        (Reason::NoDriverInSetup, "no_driver_in_setup"),
        (Reason::ZipEdition, "zip_edition"),
        (Reason::Removed, "removed"),
        (Reason::RestartPending, "restart_pending"),
        (Reason::NoEndpoint, "no_endpoint"),
        (Reason::DisabledDevice, "disabled_device"),
        (Reason::DisabledEndpoint, "disabled_endpoint"),
        (Reason::ProblemCode(52), "problem_code"),
        (Reason::OtherSession, "other_session"),
        (Reason::NoDriver, "no_driver"),
    ];
    for (reason, code) in codes {
        assert_eq!(reason.code(), code);
        assert_eq!(reason.to_string(), code);
    }
    assert_eq!(Reason::InstallFailed(12).number(), Some(12));
    assert_eq!(Reason::ProblemCode(52).number(), Some(52));
    assert_eq!(Reason::NoCable.number(), None);
}

// ---- A9 (D34; T-A6's A9 rows) ---------------------------------------------------------------

/// A 1.0 cable user after the upgrade's driver task: CrossFX's driver works, no other does, a cable
/// is installed.
fn moved_cable_user() -> ModeFacts {
    without_other_driver(everything())
}

#[test]
fn a9_is_shown_when_the_bundled_driver_moved_a_1_0_cable_user() {
    let facts = moved_cable_user();
    let resolution = resolve(&AudioMode::Auto, &facts);
    assert_eq!(resolution.effective, Some(Entry::FxsoundCrossfx));
    assert_eq!(
        a9(&resolution, &facts),
        A9::Show {
            now: Entry::FxsoundCrossfx,
            before: Entry::Cable,
        }
    );
}

#[test]
fn a9_is_not_shown_where_1_0_would_have_run_the_same() {
    // No cable: 1.0 had nothing to run.
    let facts = without_cable(moved_cable_user());
    assert_eq!(a9(&resolve(&AudioMode::Auto, &facts), &facts), A9::Checked);
    // Entry 4: the original's driver, as 1.0 ran it.
    let facts = without_crossfx_driver(everything());
    let resolution = resolve(&AudioMode::Auto, &facts);
    assert_eq!(resolution.effective, Some(Entry::FxsoundOther));
    assert_eq!(a9(&resolution, &facts), A9::Checked);
    // Another working FxSound/DFX driver beside entry 3: 1.0 ran "the driver" too.
    let facts = everything();
    let resolution = resolve(&AudioMode::Auto, &facts);
    assert_eq!(resolution.effective, Some(Entry::FxsoundCrossfx));
    assert_eq!(a9(&resolution, &facts), A9::Checked);
    // The cable, as before.
    let facts = without_other_driver(without_crossfx_driver(everything()));
    assert_eq!(a9(&resolve(&AudioMode::Auto, &facts), &facts), A9::Checked);
}

#[test]
fn a9_waits_for_the_restart_of_an_exit_30_install_and_then_decides() {
    // Before the restart: the driver installed with exit 30 has no endpoint yet, the lane is on the
    // cable, and nothing is decided.
    let mut before = moved_cable_user();
    before.crossfx_driver.devnode = None;
    before.crossfx_driver.restart_pending = true;
    let resolution = resolve(&AudioMode::Auto, &before);
    assert_eq!(resolution.effective, Some(Entry::Cable));
    assert_eq!(a9(&resolution, &before), A9::Undecided);
    // The first start after that boot, with entry 3 effective: shown.
    let after = moved_cable_user();
    assert_eq!(
        a9(&resolve(&AudioMode::Auto, &after), &after),
        A9::Show {
            now: Entry::FxsoundCrossfx,
            before: Entry::Cable,
        }
    );
}

/// Outside the console session every lane stands aside and the drivers read `other_session`
/// (review pa3): what is effective there is no answer to A9, which waits for the console session.
#[test]
fn a9_decides_nothing_outside_the_console_session() {
    let mut outside = moved_cable_user();
    outside.outside_console = true;
    outside.crossfx_driver.devnode = Some(DriverState::HeldElsewhere);
    let resolution = resolve(&AudioMode::Auto, &outside);
    assert_eq!(resolution.effective, Some(Entry::Cable));
    assert_eq!(a9(&resolution, &outside), A9::Undecided);
    // Back in the console session: decided.
    let console = moved_cable_user();
    assert_eq!(
        a9(&resolve(&AudioMode::Auto, &console), &console),
        A9::Show {
            now: Entry::FxsoundCrossfx,
            before: Entry::Cable,
        }
    );
}

/// T-U22's reading side (the driver design §3.1, D18): the edition is the installers' value only
/// for the installed `crossfx.exe`; any other copy, value or none is the `.zip`'s.
#[test]
fn the_edition_is_the_installers_word_only_for_the_installed_copy() {
    assert_eq!(Edition::of(true, Some("setup")), Edition::Setup);
    assert_eq!(Edition::of(true, Some("MSI")), Edition::Msi);
    assert_eq!(Edition::of(true, Some(" msi ")), Edition::Msi);
    for value in [None, Some(""), Some("zip"), Some("lite"), Some("setup.exe")] {
        assert_eq!(Edition::of(true, value), Edition::Zip, "{value:?}");
    }
    for value in [Some("setup"), Some("msi")] {
        assert_eq!(
            Edition::of(false, value),
            Edition::Zip,
            "running from elsewhere"
        );
    }
}
