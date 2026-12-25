//! The resolver's table (the selector design's T-A5 in its 1.1.0 rows, §7.0) and notice A9's
//! decision (T-A6's A9 rows, D34).

use super::*;

/// The facts with CrossFX's own driver working, another's working and a cable present: every
/// entry but the APO can run.
fn everything() -> ModeFacts {
    ModeFacts {
        apo: ApoFacts::default(),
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
fn an_unshipped_apo_is_never_available_never_offered() {
    for facts in every_row() {
        for chosen in AudioMode::KNOWN {
            let resolution = resolve(&chosen, &facts);
            assert_eq!(
                resolution.status(Entry::Apo),
                EntryStatus {
                    entry: Entry::Apo,
                    reason: Some(Reason::NotInThisVersion),
                },
                "an unshipped build reads not_in_this_version first"
            );
            assert!(!resolution.status(Entry::Apo).available());
            assert_ne!(
                resolution.effective,
                Some(Entry::Apo),
                "{chosen} on {facts:?}"
            );
            assert!(
                !resolution.apo_offer,
                "apo_offer never holds without shipping"
            );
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
                reason: Reason::NotInThisVersion,
            })
        );
        assert_eq!(resolution.chosen, AudioMode::Apo, "the choice stays saved");
    }
}

/// Usable APO facts: shipped, Windows 11 x64 setup install, console session, one eligible
/// registered endpoint, default-on set, no load failure.
fn usable_apo() -> ApoFacts {
    ApoFacts {
        shipped: true,
        windows_11: true,
        arm64: false,
        installed: true,
        smart_app_control: false,
        outside_console: false,
        eligible_endpoints: 1,
        registered: true,
        registration_present: true,
        enhancements_off: false,
        effect_pack: false,
        removed_by_user: false,
        restart_pending: false,
        load_failed: false,
        default_on: true,
    }
}

#[test]
fn apo_reasons_follow_the_rev4_order_first_row_wins() {
    // Each row is set on top of all the ones after it: the first applicable row must win.
    let base = ApoFacts {
        shipped: false,
        windows_11: false,
        arm64: true,
        installed: false,
        smart_app_control: true,
        outside_console: true,
        eligible_endpoints: 0,
        registered: false,
        registration_present: false,
        enhancements_off: true,
        effect_pack: true,
        removed_by_user: true,
        restart_pending: true,
        load_failed: true,
        default_on: false,
    };
    let rows: [(ApoFacts, Option<Reason>); 13] = [
        (base, Some(Reason::NotInThisVersion)),
        (
            ApoFacts {
                shipped: true,
                ..base
            },
            Some(Reason::Windows10),
        ),
        (
            ApoFacts {
                shipped: true,
                windows_11: true,
                ..base
            },
            Some(Reason::Arm64),
        ),
        (
            ApoFacts {
                shipped: true,
                windows_11: true,
                arm64: false,
                ..base
            },
            Some(Reason::ZipEdition),
        ),
        (
            ApoFacts {
                shipped: true,
                windows_11: true,
                arm64: false,
                installed: true,
                ..base
            },
            Some(Reason::SmartAppControl),
        ),
        (
            ApoFacts {
                shipped: true,
                windows_11: true,
                arm64: false,
                installed: true,
                smart_app_control: false,
                ..base
            },
            Some(Reason::OtherSession),
        ),
        (
            ApoFacts {
                shipped: true,
                windows_11: true,
                arm64: false,
                installed: true,
                smart_app_control: false,
                outside_console: false,
                ..base
            },
            Some(Reason::NoEligibleDevice),
        ),
        (
            ApoFacts {
                shipped: true,
                windows_11: true,
                arm64: false,
                installed: true,
                smart_app_control: false,
                outside_console: false,
                eligible_endpoints: 2,
                ..base
            },
            Some(Reason::EnhancementsDisabled),
        ),
        (
            ApoFacts {
                shipped: true,
                windows_11: true,
                arm64: false,
                installed: true,
                smart_app_control: false,
                outside_console: false,
                eligible_endpoints: 2,
                enhancements_off: false,
                ..base
            },
            Some(Reason::EffectPack),
        ),
        (
            ApoFacts {
                shipped: true,
                windows_11: true,
                arm64: false,
                installed: true,
                smart_app_control: false,
                outside_console: false,
                eligible_endpoints: 2,
                enhancements_off: false,
                effect_pack: false,
                // D32: a pending restart wins over the load verdict and "not set up yet".
                ..base
            },
            Some(Reason::RestartPending),
        ),
        (
            ApoFacts {
                shipped: true,
                windows_11: true,
                arm64: false,
                installed: true,
                smart_app_control: false,
                outside_console: false,
                eligible_endpoints: 2,
                enhancements_off: false,
                effect_pack: false,
                restart_pending: false,
                ..base
            },
            Some(Reason::ApoNotLoaded),
        ),
        (
            ApoFacts {
                shipped: true,
                windows_11: true,
                arm64: false,
                installed: true,
                smart_app_control: false,
                outside_console: false,
                eligible_endpoints: 2,
                enhancements_off: false,
                effect_pack: false,
                restart_pending: false,
                load_failed: false,
                ..base
            },
            Some(Reason::ApoNotSetUp),
        ),
        (
            ApoFacts {
                shipped: true,
                windows_11: true,
                arm64: false,
                installed: true,
                smart_app_control: false,
                outside_console: false,
                eligible_endpoints: 2,
                enhancements_off: false,
                effect_pack: false,
                restart_pending: false,
                load_failed: false,
                registered: true,
                removed_by_user: false,
                ..base
            },
            None,
        ),
    ];
    for (facts, expected) in rows {
        assert_eq!(facts.reason(), expected, "{facts:?}");
    }
    let usable = usable_apo();
    assert_eq!(usable.reason(), None);
    // removed_by_user alone gives not_set_up.
    assert_eq!(
        ApoFacts {
            removed_by_user: true,
            ..usable
        }
        .reason(),
        Some(Reason::ApoNotSetUp)
    );
    // The negative load verdict wins over a just-removed registration (path U, SEC-1).
    assert_eq!(
        ApoFacts {
            registered: false,
            removed_by_user: false,
            load_failed: true,
            ..usable
        }
        .reason(),
        Some(Reason::ApoNotLoaded)
    );
    // A shipped, usable host with default_on false is still usable explicitly.
    assert_eq!(
        ApoFacts {
            default_on: false,
            ..usable
        }
        .reason(),
        None
    );
}

#[test]
fn apo_default_on_and_can_install_and_offer_predicates() {
    let usable = usable_apo();
    assert!(usable.on_by_default());
    assert!(
        !ApoFacts {
            default_on: false,
            ..usable
        }
        .on_by_default()
    );
    assert!(
        !ApoFacts {
            load_failed: true,
            ..usable
        }
        .on_by_default()
    );
    // can_install ignores registration/removal/restart/load.
    assert!(usable.can_install());
    for facts in [
        ApoFacts {
            registered: false,
            ..usable
        },
        ApoFacts {
            removed_by_user: true,
            ..usable
        },
        ApoFacts {
            restart_pending: true,
            ..usable
        },
        ApoFacts {
            load_failed: true,
            ..usable
        },
        ApoFacts {
            shipped: false,
            ..usable
        },
    ] {
        assert!(facts.can_install(), "{facts:?}");
    }
    for facts in [
        ApoFacts {
            windows_11: false,
            ..usable
        },
        ApoFacts {
            arm64: true,
            ..usable
        },
        ApoFacts {
            installed: false,
            ..usable
        },
        ApoFacts {
            smart_app_control: true,
            ..usable
        },
        ApoFacts {
            outside_console: true,
            ..usable
        },
        ApoFacts {
            eligible_endpoints: 0,
            ..usable
        },
        ApoFacts {
            enhancements_off: true,
            ..usable
        },
        ApoFacts {
            effect_pack: true,
            ..usable
        },
    ] {
        assert!(!facts.can_install(), "{facts:?}");
    }
    // offer: can_install && !registered && default_on.
    assert!(!usable.offer(), "already registered: nothing to offer");
    let unregistered = ApoFacts {
        registered: false,
        ..usable
    };
    assert!(unregistered.offer());
    assert!(
        !ApoFacts {
            default_on: false,
            ..unregistered
        }
        .offer()
    );
    assert!(
        !ApoFacts {
            enhancements_off: true,
            ..unregistered
        }
        .offer()
    );
    // A11 (deferred to 1.2.1 for the UI) holds only while entry 1 is genuinely not set up:
    // a negative load verdict after path U, a pending restart and a user removal are not offers.
    for facts in [
        ApoFacts {
            load_failed: true,
            ..unregistered
        },
        ApoFacts {
            restart_pending: true,
            ..unregistered
        },
        ApoFacts {
            removed_by_user: true,
            ..unregistered
        },
    ] {
        assert!(!facts.offer(), "{facts:?}");
    }
    // Resolution.apo_offer carries it; the unregistered APO itself cannot run yet.
    let mut facts = without_crossfx_driver(without_other_driver(without_cable(everything())));
    facts.apo = unregistered;
    let resolution = resolve(&AudioMode::Auto, &facts);
    assert!(resolution.apo_offer);
    assert_eq!(resolution.effective, None);
    assert_eq!(
        resolution.status(Entry::Apo).reason,
        Some(Reason::ApoNotSetUp)
    );
}

#[test]
fn auto_prefers_drivers_then_apo_then_cable_and_respects_default_on() {
    let apo = usable_apo();
    let mut facts = everything();
    facts.apo = apo;
    assert_eq!(
        resolve(&AudioMode::Auto, &facts).effective,
        Some(Entry::FxsoundCrossfx)
    );
    let no_crossfx = without_crossfx_driver(facts);
    assert_eq!(
        resolve(&AudioMode::Auto, &no_crossfx).effective,
        Some(Entry::FxsoundOther)
    );
    let no_driver = without_other_driver(no_crossfx);
    assert!(no_driver.cable);
    assert_eq!(
        resolve(&AudioMode::Auto, &no_driver).effective,
        Some(Entry::Apo),
        "APO before the cable"
    );
    let no_cable = without_cable(no_driver);
    assert_eq!(
        resolve(&AudioMode::Auto, &no_cable).effective,
        Some(Entry::Apo)
    );
    // default_on false: auto skips the APO row and takes the cable / none.
    let mut off = no_cable;
    off.apo.default_on = false;
    assert_eq!(resolve(&AudioMode::Auto, &off).effective, None);
    let mut off_with_cable =
        without_cable(without_other_driver(without_crossfx_driver(everything())));
    off_with_cable.cable = true;
    off_with_cable.apo = ApoFacts {
        default_on: false,
        ..apo
    };
    assert_eq!(
        resolve(&AudioMode::Auto, &off_with_cable).effective,
        Some(Entry::Cable)
    );
    // Explicit apo still runs when usable, even with default_on false.
    let resolution = resolve(&AudioMode::Apo, &off_with_cable);
    assert_eq!(resolution.effective, Some(Entry::Apo));
    assert_eq!(resolution.unavailable, None);
    assert_eq!(resolution.chosen, AudioMode::Apo);
    // Explicit apo that is unavailable falls back and says why.
    let mut broken = everything();
    broken.apo = usable_apo();
    broken.apo.windows_11 = false;
    let resolution = resolve(&AudioMode::Apo, &broken);
    assert_eq!(resolution.effective, Some(Entry::FxsoundCrossfx));
    assert_eq!(
        resolution.unavailable,
        Some(Unavailable {
            entry: Entry::Apo,
            reason: Reason::Windows10,
        })
    );
}

#[test]
fn a9_is_unaffected_by_a_usable_apo() {
    // A9 compares what 1.0 would have run with the effective entry on the same facts; the APO
    // row does not change either side.
    let mut facts = moved_cable_user();
    facts.apo = usable_apo();
    let resolution = resolve(&AudioMode::Auto, &facts);
    assert_eq!(resolution.effective, Some(Entry::FxsoundCrossfx));
    assert_eq!(
        a9(&resolution, &facts),
        A9::Show {
            now: Entry::FxsoundCrossfx,
            before: Entry::Cable,
        }
    );
    let mut only_apo = without_crossfx_driver(without_other_driver(without_cable(everything())));
    only_apo.apo = usable_apo();
    let resolution = resolve(&AudioMode::Auto, &only_apo);
    assert_eq!(resolution.effective, Some(Entry::Apo));
    // 1.0 had nothing to run here (no driver, no cable): no change notice.
    assert_eq!(a9(&resolution, &only_apo), A9::Checked);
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
fn another_programs_driver_is_entry_threes_reason_after_the_protective_ones() {
    let base = without_crossfx_driver(everything());
    assert_eq!(
        base.reason(Entry::FxsoundCrossfx),
        Some(Reason::OtherDriverPresent)
    );
    // Before install_failed and edition reasons (1.2.1).
    for change in [
        (|f: &mut ModeFacts| f.crossfx_driver.install_failed = Some(12)) as fn(&mut ModeFacts),
        |f: &mut ModeFacts| f.crossfx_driver.edition = Edition::Zip,
        |f: &mut ModeFacts| f.crossfx_driver.recorded = true,
        |f: &mut ModeFacts| f.crossfx_driver.bundled = false,
    ] {
        let mut facts = base;
        change(&mut facts);
        assert_eq!(
            facts.reason(Entry::FxsoundCrossfx),
            Some(Reason::OtherDriverPresent)
        );
    }
    // After original_installed, arm64 and restart_pending.
    let mut original = base;
    original.crossfx_driver.original_installed = true;
    assert_eq!(
        original.reason(Entry::FxsoundCrossfx),
        Some(Reason::OriginalInstalled)
    );
    let mut arm64 = base;
    arm64.crossfx_driver.arm64 = true;
    assert_eq!(arm64.reason(Entry::FxsoundCrossfx), Some(Reason::Arm64));
    let mut pending = base;
    pending.crossfx_driver.restart_pending = true;
    assert_eq!(
        pending.reason(Entry::FxsoundCrossfx),
        Some(Reason::RestartPending)
    );
    // Own devnode present: its own state, not the other driver.
    let mut own = everything();
    own.crossfx_driver.devnode = Some(DriverState::DisabledDevice);
    assert_eq!(
        own.reason(Entry::FxsoundCrossfx),
        Some(Reason::DisabledDevice)
    );
    // No other driver: the ordinary edition reason returns.
    let mut plain = without_other_driver(base);
    assert_eq!(
        plain.reason(Entry::FxsoundCrossfx),
        Some(Reason::NotInstalled)
    );
    plain.crossfx_driver.edition = Edition::Zip;
    assert_eq!(
        plain.reason(Entry::FxsoundCrossfx),
        Some(Reason::ZipEdition)
    );
}

#[test]
fn the_reason_codes_are_the_designs() {
    let codes = [
        (Reason::InDevelopment, "in_development"),
        (Reason::NotInThisVersion, "not_in_this_version"),
        (Reason::Windows10, "windows_10"),
        (Reason::SmartAppControl, "smart_app_control"),
        (Reason::NoEligibleDevice, "no_eligible_device"),
        (Reason::EnhancementsDisabled, "enhancements_disabled"),
        (Reason::EffectPack, "effect_pack"),
        (Reason::ApoNotSetUp, "not_set_up"),
        (Reason::ApoNotLoaded, "not_loaded"),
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
        (Reason::OtherDriverPresent, "other_driver_present"),
    ];
    for (reason, code) in codes {
        assert_eq!(reason.code(), code);
        assert_eq!(reason.to_string(), code);
    }
    assert_eq!(Reason::InstallFailed(12).number(), Some(12));
    assert_eq!(Reason::ProblemCode(52).number(), Some(52));
    assert_eq!(Reason::NoCable.number(), None);
    // Every variant is in ALL once, with its label non-empty.
    assert_eq!(Reason::ALL.len(), 26);
    for reason in Reason::ALL {
        assert!(!reason.label().is_empty(), "{reason:?}");
        assert!(!reason.code().is_empty(), "{reason:?}");
    }
    let labels = [
        (Reason::NotInThisVersion, "Not in this version"),
        (Reason::Windows10, "Windows 11 only"),
        (Reason::SmartAppControl, "Blocked by Windows security"),
        (
            Reason::NoEligibleDevice,
            "No device can run CrossFX's effect",
        ),
        (
            Reason::EnhancementsDisabled,
            "Audio enhancements are off on every device",
        ),
        (Reason::EffectPack, "An effect pack of Windows is in use"),
        (Reason::ApoNotSetUp, "Not set up yet"),
        (
            Reason::ApoNotLoaded,
            "Windows did not load CrossFX's effect",
        ),
    ];
    for (reason, label) in labels {
        assert_eq!(reason.label(), label);
    }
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

// ---- audio input resolution (1.2.1) --------------------------------------------------------

fn input_ready() -> InputFacts {
    InputFacts {
        windows_11: true,
        installed: true,
        mic_apo: crate::apo::MicApo::Default,
        input_enabled: true,
        selected: SelectedMicrophone::Eligible { registered: true },
        ..InputFacts::default()
    }
}

#[test]
fn input_auto_keeps_120_cable_first_and_never_takes_apo_without_an_apo_output() {
    let with_cable = InputFacts {
        cable_installed: true,
        cable_free: true,
        output_apo: false,
        ..input_ready()
    };
    let res = resolve_input(&crate::AudioInputMode::Auto, &with_cable);
    assert_eq!(res.path, InputPath::Cable);
    assert_eq!(res.effective, Some(InputEntry::Cable));
    assert_eq!(res.intended, None);
    assert_eq!(res.unavailable, None);

    // Non-APO output, no free cable: no capture APO and no setup target in auto.
    let no_cable = InputFacts {
        cable_installed: true,
        cable_free: false,
        output_claims_cable: true,
        output_apo: false,
        ..input_ready()
    };
    let res = resolve_input(&crate::AudioInputMode::Auto, &no_cable);
    assert_eq!(res.path, InputPath::None(InputReason::NeedsSecondCable));
    assert_eq!(res.effective, None);
    assert_eq!(res.intended, None);
    assert_eq!(res.unavailable, None);
    assert_eq!(
        res.status(InputEntry::Cable).reason,
        Some(InputReason::NeedsSecondCable)
    );
    assert_eq!(
        res.status(InputEntry::Apo).reason,
        None,
        "APO is available explicitly"
    );

    let missing = InputFacts {
        output_apo: false,
        ..input_ready()
    };
    let res = resolve_input(&crate::AudioInputMode::Auto, &missing);
    assert_eq!(res.path, InputPath::None(InputReason::NoCable));
    assert_eq!(res.intended, None);
    assert_eq!(res.unavailable, None);
}

#[test]
fn input_auto_on_an_apo_output_registers_nothing_and_sets_up_only_when_unregistered() {
    let base = InputFacts {
        output_apo: true,
        ..input_ready()
    };
    let res = resolve_input(&crate::AudioInputMode::Auto, &base);
    assert_eq!(res.path, InputPath::Apo);
    assert_eq!(res.effective, Some(InputEntry::Apo));

    let unregistered = InputFacts {
        selected: SelectedMicrophone::Eligible { registered: false },
        ..base
    };
    let res = resolve_input(&crate::AudioInputMode::Auto, &unregistered);
    assert_eq!(res.path, InputPath::None(InputReason::NotSetUp));
    assert_eq!(res.intended, Some(InputEntry::Apo));
    assert_eq!(res.effective, None);

    let pending = InputFacts {
        restart_pending: true,
        ..base
    };
    let res = resolve_input(&crate::AudioInputMode::Auto, &pending);
    assert_eq!(res.path, InputPath::None(InputReason::RestartPending));
    assert_eq!(res.intended, Some(InputEntry::Apo));
    assert_eq!(
        res.status(InputEntry::Apo).reason,
        Some(InputReason::RestartPending),
        "the entry status agrees with the path"
    );

    let not_loaded = InputFacts {
        load_failed: true,
        ..base
    };
    let res = resolve_input(&crate::AudioInputMode::Auto, &not_loaded);
    assert_eq!(res.path, InputPath::None(InputReason::NotLoaded));
    assert_eq!(res.intended, Some(InputEntry::Apo));
    assert_eq!(
        res.status(InputEntry::Apo).reason,
        Some(InputReason::NotLoaded)
    );

    let vendor = InputFacts {
        selected: SelectedMicrophone::Ineligible {
            reason: "vendor_effects",
        },
        ..base
    };
    let res = resolve_input(&crate::AudioInputMode::Auto, &vendor);
    assert_eq!(res.path, InputPath::None(InputReason::VendorEffects));
    assert_eq!(res.intended, None);

    let win10 = InputFacts {
        windows_11: false,
        ..base
    };
    let res = resolve_input(&crate::AudioInputMode::Auto, &win10);
    assert_eq!(res.path, InputPath::None(InputReason::Windows10));
    assert_eq!(res.intended, None);
}

#[test]
fn input_explicit_apo_is_independent_of_output_and_cable() {
    // An installed free cable does not beat an explicit APO when the microphone is registered.
    let cable = InputFacts {
        cable_installed: true,
        cable_free: true,
        output_apo: false,
        ..input_ready()
    };
    let res = resolve_input(&crate::AudioInputMode::Apo, &cable);
    assert_eq!(res.path, InputPath::Apo);
    assert_eq!(res.effective, Some(InputEntry::Apo));
    assert_eq!(res.unavailable, None);

    // Eligible but unregistered: the target is APO even with a free cable (no fallback).
    let unregistered = InputFacts {
        selected: SelectedMicrophone::Eligible { registered: false },
        ..cable
    };
    let res = resolve_input(&crate::AudioInputMode::Apo, &unregistered);
    assert_eq!(res.path, InputPath::None(InputReason::NotSetUp));
    assert_eq!(res.intended, Some(InputEntry::Apo));
    assert_eq!(res.effective, None, "no cable fallback");
    assert_eq!(res.unavailable, None);
    assert_eq!(
        res.status(InputEntry::Apo).reason,
        Some(InputReason::NotSetUp)
    );

    let pending = InputFacts {
        restart_pending: true,
        ..cable
    };
    let res = resolve_input(&crate::AudioInputMode::Apo, &pending);
    assert_eq!(res.path, InputPath::None(InputReason::RestartPending));
    assert_eq!(res.intended, Some(InputEntry::Apo));
    assert_eq!(
        res.status(InputEntry::Apo).reason,
        Some(InputReason::RestartPending),
        "the explicit entry status shows the pending restart, not not_set_up"
    );
    let pending_unregistered = InputFacts {
        selected: SelectedMicrophone::Eligible { registered: false },
        restart_pending: true,
        ..cable
    };
    let res = resolve_input(&crate::AudioInputMode::Apo, &pending_unregistered);
    assert_eq!(res.path, InputPath::None(InputReason::RestartPending));
    assert_eq!(
        res.status(InputEntry::Apo).reason,
        Some(InputReason::RestartPending)
    );

    // Genuinely unavailable (Windows 10): the explicit choice stays saved, reports unavailable,
    // and the effective path falls back to auto without the APO (a free cable here).
    let win10_with_cable = InputFacts {
        windows_11: false,
        ..cable
    };
    let res = resolve_input(&crate::AudioInputMode::Apo, &win10_with_cable);
    assert_eq!(res.chosen, crate::AudioInputMode::Apo);
    assert_eq!(res.path, InputPath::Cable);
    assert_eq!(res.effective, Some(InputEntry::Cable));
    assert_eq!(
        res.unavailable,
        Some(InputUnavailable {
            entry: InputEntry::Apo,
            reason: InputReason::Windows10
        })
    );
    let win10_no_cable = InputFacts {
        windows_11: false,
        ..input_ready()
    };
    let res = resolve_input(&crate::AudioInputMode::Apo, &win10_no_cable);
    assert_eq!(res.path, InputPath::None(InputReason::NoCable));
    assert_eq!(res.effective, None);
    assert_eq!(res.unavailable.unwrap().reason, InputReason::Windows10);

    for (facts, reason) in [
        (
            InputFacts {
                arm64: true,
                ..cable
            },
            InputReason::Arm64,
        ),
        (
            InputFacts {
                installed: false,
                ..cable
            },
            InputReason::NotInstalled,
        ),
        (
            InputFacts {
                smart_app_control: true,
                ..cable
            },
            InputReason::SmartAppControl,
        ),
        (
            InputFacts {
                outside_console: true,
                ..cable
            },
            InputReason::OtherSession,
        ),
        (
            InputFacts {
                mic_apo: crate::apo::MicApo::None,
                ..cable
            },
            InputReason::MicApoNone,
        ),
        (
            InputFacts {
                selected: SelectedMicrophone::None,
                ..cable
            },
            InputReason::NoMicrophone,
        ),
        (
            InputFacts {
                pc_sound_in_mic: true,
                ..cable
            },
            InputReason::PcSoundInMic,
        ),
    ] {
        let res = resolve_input(&crate::AudioInputMode::Apo, &facts);
        assert_eq!(res.unavailable.unwrap().reason, reason);
    }
}

#[test]
fn input_explicit_cable_has_no_apo_fallback_and_reports_its_reason() {
    let free = InputFacts {
        cable_installed: true,
        cable_free: true,
        ..input_ready()
    };
    let res = resolve_input(&crate::AudioInputMode::Cable, &free);
    assert_eq!(res.path, InputPath::Cable);
    assert_eq!(res.effective, Some(InputEntry::Cable));
    assert_eq!(res.unavailable, None);

    for (facts, reason) in [
        (
            InputFacts {
                cable_installed: false,
                ..input_ready()
            },
            InputReason::NoCable,
        ),
        (
            InputFacts {
                cable_installed: true,
                cable_free: false,
                output_claims_cable: true,
                ..input_ready()
            },
            InputReason::NeedsSecondCable,
        ),
        (
            InputFacts {
                cable_installed: true,
                cable_free: false,
                cable_in_use: true,
                ..input_ready()
            },
            InputReason::CableInUse,
        ),
    ] {
        let res = resolve_input(&crate::AudioInputMode::Cable, &facts);
        assert_eq!(res.path, InputPath::None(reason));
        assert_eq!(res.effective, None);
        assert_eq!(res.intended, None);
        assert_eq!(
            res.status(InputEntry::Apo).reason,
            None,
            "eligible APO not taken"
        );
        assert_eq!(
            res.unavailable,
            Some(InputUnavailable {
                entry: InputEntry::Cable,
                reason
            })
        );
    }
}

#[test]
fn input_off_clears_path_target_and_unavailability_but_keeps_the_saved_choice() {
    let off = InputFacts {
        input_enabled: false,
        windows_11: false,
        cable_installed: true,
        cable_free: true,
        ..input_ready()
    };
    for mode in [
        crate::AudioInputMode::Auto,
        crate::AudioInputMode::Apo,
        crate::AudioInputMode::Cable,
    ] {
        let res = resolve_input(&mode, &off);
        assert_eq!(res.path, InputPath::None(InputReason::InputOff));
        assert_eq!(res.effective, None);
        assert_eq!(res.intended, None);
        assert_eq!(res.unavailable, None);
        assert_eq!(res.chosen, mode);
    }
}

/// What the lists of microphones ask while the microphone is off: whether one can be picked without
/// a cable. As it was with the microphone on, or "Off" would be a way in with no way out.
#[test]
fn a_microphone_switched_off_wants_the_apo_as_it_did_when_on() {
    let on = InputFacts {
        output_apo: true,
        ..input_ready()
    };
    let ineligible = InputFacts {
        selected: SelectedMicrophone::Ineligible {
            reason: "ineligible",
        },
        ..on
    };
    let pc_sound = InputFacts {
        pc_sound_in_mic: true,
        ..on
    };
    let not_shipped = InputFacts {
        mic_apo: crate::apo::MicApo::None,
        ..on
    };
    let (auto, cable) = (crate::AudioInputMode::Auto, crate::AudioInputMode::Cable);
    for (mode, facts, wants) in [
        (&auto, on, true),
        (&auto, ineligible, true),
        (&auto, input_ready(), false),
        (&cable, on, false),
        (&auto, pc_sound, false),
        (&auto, not_shipped, false),
    ] {
        for input_enabled in [true, false] {
            let facts = InputFacts {
                input_enabled,
                ..facts
            };
            assert_eq!(
                resolve_input(mode, &facts).wants_the_apo(),
                wants,
                "{mode:?} {facts:?}"
            );
        }
    }
}

#[test]
fn unknown_input_values_are_kept_verbatim_and_run_as_auto() {
    let facts = InputFacts {
        cable_installed: true,
        cable_free: true,
        ..input_ready()
    };
    let saved = crate::AudioInputMode::Other("future-mode".into());
    let res = resolve_input(&saved, &facts);
    assert_eq!(res.chosen, saved);
    assert_eq!(res.path, InputPath::Cable, "unknown runs as auto");
    assert_eq!(
        resolve_input(&saved, &input_ready()).path,
        InputPath::None(InputReason::NoCable)
    );
}

#[test]
fn capture_registration_includes_pending_and_com() {
    let facts = InputFacts {
        capture_registered: false,
        capture_pending: true,
        ..input_ready()
    };
    let res = resolve_input(&crate::AudioInputMode::Auto, &facts);
    assert!(res.capture_registered());
    let facts = InputFacts {
        capture_registered: true,
        ..input_ready()
    };
    assert!(resolve_input(&crate::AudioInputMode::Auto, &facts).capture_registered());
}

#[test]
fn input_cable_in_use_is_reported_when_a_second_cable_is_occupied() {
    let facts = InputFacts {
        cable_installed: true,
        cable_free: false,
        output_claims_cable: true,
        cable_in_use: true,
        output_apo: false,
        ..input_ready()
    };
    let auto = resolve_input(&crate::AudioInputMode::Auto, &facts);
    assert_eq!(auto.path, InputPath::None(InputReason::CableInUse));
    assert_eq!(
        auto.status(InputEntry::Cable).reason,
        Some(InputReason::CableInUse)
    );
    let explicit = resolve_input(&crate::AudioInputMode::Cable, &facts);
    assert_eq!(explicit.path, InputPath::None(InputReason::CableInUse));
    assert_eq!(
        explicit.unavailable,
        Some(InputUnavailable {
            entry: InputEntry::Cable,
            reason: InputReason::CableInUse
        })
    );
    // The output claims the only cable and nothing else holds a cable: still a second one needed.
    let one = InputFacts {
        cable_in_use: false,
        ..facts
    };
    let explicit = resolve_input(&crate::AudioInputMode::Cable, &one);
    assert_eq!(
        explicit.unavailable.unwrap().reason,
        InputReason::NeedsSecondCable
    );
}
