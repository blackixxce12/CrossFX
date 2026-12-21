//! The driver's facts against devnodes and endpoints written out by hand (the driver design §4.2,
//! §4.3; T-U8's driver rows, T-U19/T-U20 as the engine meets them, "same device, new GUID").

use crossfx_core::AudioMode;
use crossfx_core::audio_mode::{self, Entry, Reason};
use crossfx_core::fxvad::{Record, RecordKeys, Tag, TagRead};

use super::*;
use crate::wasapi::endpoints::Parent;
use crate::wasapi::endpoints::tests::{OUT, cable, endpoint, fxsound, speakers, virtual_endpoint};

/// The instance id of CrossFX's devnode in these tests, and of another program's.
pub(crate) const OURS: &str = r"ROOT\MEDIA\0001";
pub(crate) const THEIRS: &str = r"ROOT\MEDIA\0000";
/// The record's id and the devnode's first-install time.
pub(crate) const RECORD_ID: &str = "{6f1f3a52-35a4-4e0e-9d39-0d3f7f2b9e11}";
pub(crate) const FIRST_INSTALL: u64 = 133_500_000_000_000_000;

/// An FxSound endpoint `id` on devnode `instance`, as the enumeration reads it: its parent bound to
/// `FXVAD`.
pub(crate) fn fxsound_on(id: &str, name: &str, instance: &str) -> Endpoint {
    Endpoint {
        parent: Some(Parent {
            instance_id: instance.to_owned(),
            service: Some("FXVAD".to_owned()),
            hardware_ids: vec![r"ROOT\FXVAD".to_owned()],
            compatible_ids: Vec::new(),
            working: true,
        }),
        ..virtual_endpoint(id, OUT, name, "FxSound Speakers", "FxSound Audio Enhancer")
    }
}

/// The FxSound endpoint on CrossFX's devnode, and the one on another program's.
pub(crate) fn our_fxsound() -> Endpoint {
    fxsound_on(
        "{0.0.0.00000000}.{c0ffee01}",
        "FxSound Speakers (FxSound Audio Enhancer)",
        OURS,
    )
}

pub(crate) fn their_fxsound() -> Endpoint {
    fxsound_on(
        "{0.0.0.00000000}.{c0ffee00}",
        "2- FxSound Speakers (FxSound Audio Enhancer)",
        THEIRS,
    )
}

/// CrossFX's devnode as the scan reads it: tagged by CrossFX with the record's id.
pub(crate) fn our_devnode() -> DriverDevnode {
    DriverDevnode {
        devnode: fxvad::Devnode {
            instance_id: OURS.to_owned(),
            hardware_ids: vec![r"ROOT\FXVAD".to_owned()],
            first_install_date: Some(FIRST_INSTALL),
            tag: TagRead::Read(Tag {
                record_id: Some(RECORD_ID.to_owned()),
                created_by_crossfx: true,
                first_install_date: Some(FIRST_INSTALL),
            }),
        },
        kind: DriverKind::Fxvad,
        problem: None,
        disabled_endpoint: false,
    }
}

/// The original FxSound's devnode: FxSound's own spelling, no tag.
pub(crate) fn their_devnode() -> DriverDevnode {
    DriverDevnode {
        devnode: fxvad::Devnode {
            instance_id: THEIRS.to_owned(),
            hardware_ids: vec![r"Root\FXVAD".to_owned()],
            first_install_date: Some(FIRST_INSTALL - 1),
            tag: TagRead::Absent,
        },
        kind: DriverKind::Fxvad,
        problem: None,
        disabled_endpoint: false,
    }
}

/// CrossFX's record for [`our_devnode`].
pub(crate) fn our_record() -> Record {
    Record {
        version: 1,
        keys: RecordKeys {
            record_id: RECORD_ID.to_owned(),
            device_instance_id: OURS.to_owned(),
            device_first_install_date: Some(FIRST_INSTALL),
        },
        ..Record::default()
    }
}

/// A setup install with the driver bundled and CrossFX's record.
pub(crate) fn setup_install() -> InstallFacts {
    InstallFacts {
        record: Some(our_record()),
        edition: Edition::Setup,
        bundled: true,
        ..InstallFacts::default()
    }
}

fn scan(devnodes: Vec<DriverDevnode>, install: InstallFacts) -> Scan {
    Scan { devnodes, install }
}

fn no_one_holds(_: &str) -> bool {
    false
}

#[test]
fn crossfx_s_devnode_is_entry_3_and_its_endpoints_are_its_own() {
    let endpoints = [speakers(), our_fxsound(), their_fxsound()];
    let facts = super::facts(
        &endpoints,
        &scan(vec![our_devnode(), their_devnode()], setup_install()),
        no_one_holds,
        ApoFacts::default(),
    );
    assert_eq!(
        facts.mode.crossfx_driver.devnode,
        Some(DriverState::Working)
    );
    assert_eq!(facts.mode.other_driver, Some(DriverState::Working));
    assert_eq!(facts.owned, [our_fxsound().id]);
    assert!(!facts.mode.cable);
    let resolution = audio_mode::resolve(&AudioMode::Auto, &facts.mode);
    assert_eq!(resolution.effective, Some(Entry::FxsoundCrossfx));
}

#[test]
fn without_the_record_and_tag_no_devnode_is_crossfx_s() {
    let endpoints = [speakers(), our_fxsound()];
    // The tag says CrossFX, but its first-install time disagrees: another devnode at that id.
    let mut retagged = our_devnode();
    retagged.devnode.first_install_date = Some(FIRST_INSTALL + 1);
    let facts = super::facts(
        &endpoints,
        &scan(vec![retagged], InstallFacts::default()),
        no_one_holds,
        ApoFacts::default(),
    );
    assert_eq!(facts.mode.crossfx_driver.devnode, None);
    assert_eq!(facts.mode.other_driver, Some(DriverState::Working));
    assert!(facts.owned.is_empty());
    // The record and an unreadable tag: owned by the record's three facts.
    let mut unreadable = our_devnode();
    unreadable.devnode.tag = TagRead::Unreadable;
    let facts = super::facts(
        &endpoints,
        &scan(vec![unreadable], setup_install()),
        no_one_holds,
        ApoFacts::default(),
    );
    assert_eq!(facts.owned, [our_fxsound().id]);
}

/// The devnode's states (module docs, "A devnode's state"), each entry 3's reason as §4.1 gives it.
#[test]
fn a_devnode_s_problem_code_and_its_disabled_endpoint_are_its_state() {
    let cases = [
        (
            Some(22),
            false,
            Some(DriverState::DisabledDevice),
            Reason::DisabledDevice,
        ),
        (
            Some(52),
            false,
            Some(DriverState::Problem(52)),
            Reason::ProblemCode(52),
        ),
        (
            Some(10),
            false,
            Some(DriverState::Problem(10)),
            Reason::ProblemCode(10),
        ),
        (
            None,
            true,
            Some(DriverState::DisabledEndpoint),
            Reason::DisabledEndpoint,
        ),
    ];
    for (problem, disabled_endpoint, state, reason) in cases {
        let mut devnode = our_devnode();
        devnode.problem = problem;
        devnode.disabled_endpoint = disabled_endpoint;
        // No active endpoint of it is listed: disabled or broken, it has none.
        let facts = super::facts(
            &[speakers()],
            &scan(vec![devnode], setup_install()),
            no_one_holds,
            ApoFacts::default(),
        );
        assert_eq!(facts.mode.crossfx_driver.devnode, state, "{problem:?}");
        assert_eq!(
            facts.mode.reason(Entry::FxsoundCrossfx),
            Some(reason),
            "{problem:?}"
        );
        assert!(facts.owned.is_empty());
    }
    // Present, no problem, no endpoint at all: K3's "no endpoint", never "removed" (review pa1).
    let facts = super::facts(
        &[speakers()],
        &scan(vec![our_devnode()], setup_install()),
        no_one_holds,
        ApoFacts::default(),
    );
    assert_eq!(
        facts.mode.crossfx_driver.devnode,
        Some(DriverState::NoEndpoint)
    );
    assert_eq!(
        facts.mode.reason(Entry::FxsoundCrossfx),
        Some(Reason::NoEndpoint)
    );
    // Exit 30, before the restart (R11): `restart_pending`, with the record or without it.
    let written = 133_600_000_000_000_000;
    let pending = InstallFacts {
        outcome: Some(fxvad::OUTCOME_RESTART_PENDING),
        outcome_time: Some(written),
        boot: Some(written - 10),
        ..setup_install()
    };
    for install in [
        pending.clone(),
        InstallFacts {
            record: None,
            ..pending
        },
    ] {
        let facts = super::facts(
            &[speakers()],
            &scan(vec![our_devnode()], install.clone()),
            no_one_holds,
            ApoFacts::default(),
        );
        let reason = facts.mode.reason(Entry::FxsoundCrossfx);
        // Without the record the devnode is CrossFX's by its tag alone.
        assert_eq!(reason, Some(Reason::RestartPending), "{install:?}");
        assert_eq!(
            audio_mode::resolve(&AudioMode::Auto, &facts.mode).effective,
            None,
            "it never runs before its restart"
        );
    }
}

/// Entry 4 never stands on an endpoint of CrossFX's devnode, whatever that devnode's state (review
/// pa2): a problem code with the endpoint still listed keeps it out of `ours`' complement.
#[test]
fn a_broken_crossfx_devnode_s_endpoint_is_never_entry_4_s() {
    let mut broken = our_devnode();
    broken.problem = Some(14);
    let endpoints = [speakers(), our_fxsound(), their_fxsound()];
    let facts = super::facts(
        &endpoints,
        &scan(vec![broken, their_devnode()], setup_install()),
        no_one_holds,
        ApoFacts::default(),
    );
    assert_eq!(
        facts.mode.crossfx_driver.devnode,
        Some(DriverState::Problem(14))
    );
    assert!(facts.owned.is_empty(), "entry 3 does not run on it");
    assert_eq!(facts.ours, [our_fxsound().id], "but it stays CrossFX's");
    let resolution = audio_mode::resolve(&AudioMode::Auto, &facts.mode);
    assert_eq!(resolution.effective, Some(Entry::FxsoundOther));
    let kinds =
        crate::wasapi::endpoints::OutputKinds::of(resolution.effective, &facts.owned, &facts.ours);
    let plan = crate::wasapi::endpoints::plan(&endpoints, kinds, true, None, |_| false);
    assert_eq!(
        plan.output.map(|device| device.render),
        Some(their_fxsound().id),
        "entry 4's lane on another program's device, never on CrossFX's"
    );
    // With only CrossFX's broken devnode there, entry 4 has nothing to stand on.
    let endpoints = [speakers(), our_fxsound()];
    let mut broken = our_devnode();
    broken.problem = Some(14);
    let facts = super::facts(
        &endpoints,
        &scan(vec![broken], setup_install()),
        no_one_holds,
        ApoFacts::default(),
    );
    let kinds = crate::wasapi::endpoints::OutputKinds::OtherDriver(&facts.ours);
    let plan = crate::wasapi::endpoints::plan(&endpoints, kinds, true, None, |_| false);
    assert_eq!(plan.output, None);
}

#[test]
fn a_devnode_another_session_holds_works_but_is_not_free() {
    let endpoints = [speakers(), our_fxsound()];
    let facts = super::facts(
        &endpoints,
        &scan(vec![our_devnode()], setup_install()),
        |instance| instance == OURS,
        ApoFacts::default(),
    );
    assert_eq!(
        facts.mode.crossfx_driver.devnode,
        Some(DriverState::HeldElsewhere)
    );
    assert_eq!(
        facts.mode.reason(Entry::FxsoundCrossfx),
        Some(Reason::OtherSession)
    );
    assert!(facts.owned.is_empty(), "not this session's to stand on");
}

/// An FxSound endpoint the scan found no devnode for — its parent unread, known by its names alone,
/// as 1.0 knew every one — is entry 4's, and with no scan at all the facts are 1.0's.
#[test]
fn an_endpoint_known_by_its_names_alone_is_another_program_s() {
    let endpoints = [speakers(), fxsound()];
    let facts = super::facts(
        &endpoints,
        &Scan::default(),
        no_one_holds,
        ApoFacts::default(),
    );
    assert_eq!(facts.mode.crossfx_driver.devnode, None);
    assert_eq!(facts.mode.other_driver, Some(DriverState::Working));
    assert!(facts.owned.is_empty());
    assert_eq!(
        facts.mode,
        crate::wasapi::endpoints::lane_facts(&endpoints, &[]),
        "1.0's facts"
    );
    let [cable_in, cable_out] = cable();
    let endpoints = [speakers(), cable_in, cable_out];
    let facts = super::facts(
        &endpoints,
        &Scan::default(),
        no_one_holds,
        ApoFacts::default(),
    );
    assert!(facts.mode.cable);
    assert_eq!(facts.mode.other_driver, None);
}

/// The classifier decides before the names (the driver design §4.3): an endpoint whose devnode is
/// bound to another service is no FxSound driver whatever it is called, and one bound to `FXVAD`
/// is, whatever it is called.
#[test]
fn the_bound_service_decides_before_the_names() {
    let impostor = Endpoint {
        parent: Some(Parent {
            instance_id: r"ROOT\MEDIA\0007".to_owned(),
            service: Some("SomeOtherAudio".to_owned()),
            ..Parent::default()
        }),
        ..fxsound()
    };
    assert_eq!(impostor.virtual_kind(), None);
    let renamed = fxsound_on("{0.0.0.00000000}.{c0ffee02}", "Колонки обработки", OURS);
    assert_eq!(renamed.virtual_kind(), Some(VirtualKind::FxSound));
    assert_eq!(
        renamed.fxsound_driver().map(|c| c.basis),
        Some(fxvad::Basis::Service)
    );
    // No service bound, the hardware id says it: by the id.
    let unbound = Endpoint {
        parent: Some(Parent {
            instance_id: OURS.to_owned(),
            service: None,
            hardware_ids: vec![r"root\fxvad".to_owned()],
            compatible_ids: Vec::new(),
            working: true,
        }),
        ..endpoint(
            "{0.0.0.00000000}.{c0ffee03}",
            OUT,
            "Speakers",
            "Speakers",
            "",
        )
    };
    assert_eq!(unbound.virtual_kind(), Some(VirtualKind::FxSound));
    // Unread: the names, as in 1.0.
    assert_eq!(fxsound().virtual_kind(), Some(VirtualKind::FxSound));
    assert_eq!(speakers().virtual_kind(), None);
}

/// "Same device, new GUID" (the driver design §4.3, AGENTS.md §6): the endpoint of CrossFX's
/// devnode re-created under a new id is still entry 3's, found by its parent at the next read.
#[test]
fn the_same_devnode_under_a_new_endpoint_id_is_still_crossfx_s() {
    let scan = scan(vec![our_devnode()], setup_install());
    let before = super::facts(
        &[speakers(), our_fxsound()],
        &scan,
        no_one_holds,
        ApoFacts::default(),
    );
    let recreated = fxsound_on(
        "{0.0.0.00000000}.{c0ffee09}",
        "FxSound Speakers (FxSound Audio Enhancer)",
        OURS,
    );
    let after = super::facts(
        &[speakers(), recreated.clone()],
        &scan,
        no_one_holds,
        ApoFacts::default(),
    );
    assert_eq!(before.owned, [our_fxsound().id]);
    assert_eq!(after.owned, [recreated.id]);
    assert_eq!(after.mode, before.mode);
}

/// The install's facts land in entry 3's facts unchanged: §4.1's reasons follow from them.
#[test]
fn the_install_s_facts_are_entry_3_s() {
    let cases = [
        (
            InstallFacts {
                original_installed: true,
                ..setup_install()
            },
            Reason::OriginalInstalled,
        ),
        (
            InstallFacts {
                arm64: true,
                record: None,
                ..setup_install()
            },
            Reason::Arm64,
        ),
        (
            InstallFacts {
                outcome: Some(13),
                ..setup_install()
            },
            Reason::InstallFailed(13),
        ),
        (
            InstallFacts {
                record: None,
                ..setup_install()
            },
            Reason::NotInstalled,
        ),
        (
            InstallFacts {
                record: None,
                edition: Edition::Msi,
                ..setup_install()
            },
            Reason::MsiFeatureOff,
        ),
        (
            InstallFacts {
                bundled: false,
                ..setup_install()
            },
            Reason::NoDriverInSetup,
        ),
        (InstallFacts::default(), Reason::ZipEdition),
        (setup_install(), Reason::Removed),
    ];
    for (install, reason) in cases {
        let facts = super::facts(
            &[speakers()],
            &scan(Vec::new(), install.clone()),
            no_one_holds,
            ApoFacts::default(),
        );
        assert_eq!(
            facts.mode.reason(Entry::FxsoundCrossfx),
            Some(reason),
            "{install:?}"
        );
    }
    let written = 133_600_000_000_000_000;
    let pending = InstallFacts {
        outcome: Some(fxvad::OUTCOME_RESTART_PENDING),
        outcome_time: Some(written),
        boot: Some(written - 10),
        ..setup_install()
    };
    let facts = super::facts(
        &[speakers()],
        &scan(Vec::new(), pending.clone()),
        no_one_holds,
        ApoFacts::default(),
    );
    assert!(facts.mode.crossfx_driver.restart_pending);
    assert_eq!(facts.mode.crossfx_driver.install_failed, None);
    let booted = InstallFacts {
        boot: Some(written + 10),
        ..pending
    };
    let facts = super::facts(
        &[speakers()],
        &scan(Vec::new(), booted),
        no_one_holds,
        ApoFacts::default(),
    );
    assert!(!facts.mode.crossfx_driver.restart_pending);
}

/// Several devnodes of one entry: the best state is told, a working one first.
#[test]
fn of_two_devnodes_of_one_entry_the_working_one_counts() {
    let mut broken = their_devnode();
    broken.devnode.instance_id = r"ROOT\MEDIA\0003".to_owned();
    broken.problem = Some(52);
    let endpoints = [speakers(), their_fxsound()];
    let facts = super::facts(
        &endpoints,
        &scan(
            vec![broken.clone(), their_devnode()],
            InstallFacts::default(),
        ),
        no_one_holds,
        ApoFacts::default(),
    );
    assert_eq!(facts.mode.other_driver, Some(DriverState::Working));
    let facts = super::facts(
        &[speakers()],
        &scan(vec![broken], InstallFacts::default()),
        no_one_holds,
        ApoFacts::default(),
    );
    assert_eq!(facts.mode.other_driver, Some(DriverState::Problem(52)));
}

/// r3 (wave 2 fix round 2): the engine's "the original is installed" fact is the helper's rule —
/// `crossfx_core::fxvad::product_query` over the machine-context answers — never a second one (a
/// per-user registration alone would otherwise count here and not in the helper).
#[test]
fn the_original_installed_fact_uses_the_helper_s_product_rule() {
    // A Windows checkout may have CRLF line ends (core.autocrlf).
    let source = include_str!("../com/install.rs").replace("\r\n", "\n");
    let start = source
        .find("fn original_installed() -> bool {")
        .expect("original_installed");
    let body = &source[start..start + source[start..].find("\n}\n").expect("its end")];
    assert!(body.contains("MSIINSTALLCONTEXT_MACHINE"), "{body}");
    assert!(
        body.contains("fxvad::MachineRegistration::from_answer(answer)"),
        "{body}"
    );
    assert!(
        body.contains("fxvad::product_query(enumeration_error, &related).installed()"),
        "{body}"
    );
}
