//! The CI-only parts on the fake system and as pure rules (driver design rev 2 §6.3, `crate::ci`):
//!
//! - the flags: a build without the features leaves them to the parser, which refuses them by
//!   name — the packaged helper's T-B4, and the very lines `build-windows.ps1` runs it with; a CI
//!   build takes them, for `install` only;
//! - T-C5's decorator: the run ends right after each crash point, and the next run recovers it,
//!   as T-U4's aborts of the fake do; a failed call is not a crash point;
//! - T-C0's acceptance: only with the option, only on a server, only for problem codes 52 and 39,
//!   and the bound driver is still E5's check;
//! - T-C6's tool: its guards and what it may remove.

use super::*;
use crate::ci::{self, Build, FaultPoint, Flags, ToolFacts};
use crate::cli;

fn args(line: &str) -> Vec<String> {
    line.split_whitespace().map(str::to_owned).collect()
}

const NONE: Build = Build {
    faults: false,
    server_accept: false,
};
const BOTH: Build = Build {
    faults: true,
    server_accept: true,
};

/// T-B4's two lines (build-windows.ps1's `Assert-CiFlagsRefused`): the packaged helper refuses
/// each flag by name before it does anything; a CI build refuses the same line too (its
/// `--dry-run`), so running them can never install anything with either build.
#[test]
fn t_b4_the_packaged_helper_refuses_the_ci_only_flags_by_name() {
    for (line, flag) in [
        (
            "install --ci-fault-after stage --dry-run",
            "--ci-fault-after",
        ),
        ("install --ci-probe --dry-run", "--ci-probe"),
        ("install --ci-fault-after tag", "--ci-fault-after"),
        ("install --ci-probe", "--ci-probe"),
        ("plan --ci-probe", "--ci-probe"),
    ] {
        let mut parsed = args(line);
        assert_eq!(ci::take_flags(&mut parsed, NONE), Ok(Flags::default()));
        assert_eq!(
            parsed,
            args(line),
            "{line}: nothing taken without the features"
        );
        let error = cli::parse(&parsed).expect_err(line);
        assert!(
            error.ends_with(&format!("does not take {flag}")),
            "{line}: {error}"
        );
    }
    for line in [
        "install --ci-fault-after stage --dry-run",
        "install --ci-probe --dry-run",
    ] {
        let mut parsed = args(line);
        assert!(ci::take_flags(&mut parsed, BOTH).is_ok(), "{line}");
        assert_eq!(
            cli::parse(&parsed),
            Err("install does not take --dry-run".into()),
            "{line}: a CI build refuses the line as well"
        );
    }
}

/// The build the check set tests is the packaged helper's: neither feature.
#[test]
#[cfg(not(any(feature = "ci-faults", feature = "ci-server-accept")))]
fn the_ordinary_build_has_no_ci_only_feature() {
    assert_eq!(Build::this(), NONE);
}

#[test]
fn a_ci_build_takes_its_flags_for_install_only() {
    let mut line = args("install --ci-fault-after register --owned-only");
    assert_eq!(
        ci::take_flags(&mut line, BOTH),
        Ok(Flags {
            fault_after: Some(FaultPoint::Register),
            probe: false
        })
    );
    assert_eq!(line, args("install --owned-only"));
    let mut line = args("install --record-id {AAAAAAAA-0000-4000-8000-000000000001} --ci-probe");
    assert_eq!(
        ci::take_flags(&mut line, BOTH),
        Ok(Flags {
            fault_after: None,
            probe: true
        })
    );
    assert_eq!(
        line,
        args("install --record-id {AAAAAAAA-0000-4000-8000-000000000001}")
    );
    // A build with one feature takes only its own flag; the other stays for the parser.
    let faults_only = Build {
        faults: true,
        server_accept: false,
    };
    let mut line = args("install --ci-probe");
    assert_eq!(ci::take_flags(&mut line, faults_only), Ok(Flags::default()));
    assert!(cli::parse(&line).is_err());
    for bad in [
        "install --ci-fault-after",
        "install --ci-fault-after e9",
        "install --ci-fault-after stage --ci-fault-after tag",
        "install --ci-probe --ci-probe",
        "plan --ci-probe",
        "remove --ci-fault-after stage",
    ] {
        assert!(ci::take_flags(&mut args(bad), BOTH).is_err(), "{bad}");
    }
}

#[test]
fn the_fault_points_are_t_u4s_crash_points() {
    assert_eq!(
        FaultPoint::ALL.map(FaultPoint::name),
        ["stage", "create", "register", "tag", "install"]
    );
    for point in FaultPoint::ALL {
        assert_eq!(FaultPoint::parse(point.name()), Some(point));
    }
    assert_eq!(FaultPoint::parse("Stage"), None);
    // Not a code of the helper's own table.
    assert!(
        Exit::ALL
            .iter()
            .all(|code| u32::from(code.code()) != ci::FAULT_EXIT)
    );
}

fn abort(point: FaultPoint) -> ! {
    panic!("ci fault after {}", point.name())
}

/// T-C5 on the fake: the decorator ends the run right after the point's call (its change is the
/// last one made), with the write-ahead record saying `Installing`; the next ordinary run finishes
/// it through row 3, with one device and no stray package.
#[test]
fn t_c5_a_fault_after_each_crash_point_is_recovered() {
    for point in FaultPoint::ALL {
        let mut fake = Fake::new();
        let mut record = FakeRecord::default();
        let crashed = catch_unwind(AssertUnwindSafe(|| {
            let deadline = deadline(&fake);
            let mut faulting = ci::Faulting::new(&mut fake, point, abort);
            engine::install(&mut faulting, &mut record, &deadline, &options())
        }));
        assert!(crashed.is_err(), "{point:?}: the run ended");
        let last = fake.changes().last().cloned().unwrap_or_default();
        assert!(
            last.starts_with(&format!("!{} ", point.name()))
                || last == format!("!{}", point.name()),
            "{point:?}: the last change is {last:?}"
        );
        assert!(
            !fake.changes().iter().any(|c| c.starts_with("!outcome")),
            "{point:?}: a crash writes no outcome"
        );
        fake.element = None;
        assert_eq!(
            read(&record).expect("the write-ahead record").state,
            Some(RecordState::Installing),
            "{point:?}"
        );
        let report = install(&mut fake, &mut record);
        assert_eq!(report.exit, Exit::Changed, "{point:?}: {:#?}", report.lines);
        assert!(
            report.lines.iter().any(|l| l.contains("row 3")),
            "{point:?}"
        );
        assert_eq!(crossfx_devnodes(&fake).len(), 1, "{point:?}");
        assert_eq!(read(&record).unwrap().state, Some(RecordState::Installed));
        assert!(fake.store.len() <= 1, "{point:?}: {:?}", fake.store);
    }
}

/// The same faults on a server that refuses the driver at its load (a problem code after E4, E5
/// fails without the acceptance): every fault fires, the next run undoes the interrupted one and
/// its own, and nothing of the driver is left but E1's one unused package after a fault right
/// after staging (rev 2 §3.2.4). This is the problem-code case of T-C5; T-C0 classes code 52 or
/// 39 as branch A, another code as branch none. The refusals at staging (E1) and at the install
/// (E4), branch none's other two forms, are the test below.
#[test]
fn t_c5_a_refusal_at_the_load_the_next_run_undoes_everything() {
    for point in FaultPoint::ALL {
        let mut fake = Fake::new();
        fake.platform.workstation = Some(false);
        fake.install_ends = InstallEnds::NotLoaded(52);
        let mut record = FakeRecord::default();
        let crashed = catch_unwind(AssertUnwindSafe(|| {
            let deadline = deadline(&fake);
            let mut faulting = ci::Faulting::new(&mut fake, point, abort);
            engine::install(&mut faulting, &mut record, &deadline, &options())
        }));
        assert!(crashed.is_err(), "{point:?}");
        fake.element = None;
        let report = install(&mut fake, &mut record);
        assert_eq!(report.exit, Exit::Failed, "{point:?}: {:#?}", report.lines);
        assert!(crossfx_devnodes(&fake).is_empty(), "{point:?}");
        assert!(read(&record).is_none(), "{point:?}");
        if point == FaultPoint::Stage {
            // Rev 2 §3.2.4, E1: "An interruption between the staging and that write leaves one
            // unused staged package. CrossFX never deletes it, because it cannot prove it added
            // it." The next run finds it staged (its E1 skipped, or the package staged already)
            // and says so; it is left unused when that run fails;
            // T-C5's leg deletes it on the runner afterwards (driver-legs.ps1).
            assert_eq!(fake.store.len(), 1, "{:?}", fake.store);
            assert!(
                report.lines.iter().any(|l| l.contains("was staged already")
                    || l.starts_with("E1 skipped: a staged FxSound package")),
                "{:#?}",
                report.lines
            );
        } else {
            assert!(fake.store.is_empty(), "{point:?}: {:?}", fake.store);
        }
    }
}

/// T-C5's branch none when T-C0's refusal point is staging (E1) or the install (E4): a fault
/// after a point before the refusal fires (exit 250 in CI, the record left `Installing`) and the
/// next run, refused the same way, undoes everything; a fault after the refusal point, or after
/// any point behind it, never fires, because the decorator acts only after a call that succeeded:
/// that run is a plain refusal, no record and nothing of the driver left. This is what
/// `driver-legs.ps1` asserts per point with `Test-FaultFires` (payload-checks.ps1).
#[test]
fn t_c5_a_refusal_at_staging_or_at_the_install_ends_the_points_after_it_as_plain_refusals() {
    for (fail, refused) in [
        ("!stage", FaultPoint::Stage),
        ("!install", FaultPoint::Install),
    ] {
        for point in FaultPoint::ALL {
            let mut fake = Fake::new();
            fake.platform.workstation = Some(false);
            fake.fail = Some(fail);
            let mut record = FakeRecord::default();
            let fires = (point as usize) < (refused as usize);
            let run = catch_unwind(AssertUnwindSafe(|| {
                let deadline = deadline(&fake);
                let mut faulting = ci::Faulting::new(&mut fake, point, abort);
                engine::install(&mut faulting, &mut record, &deadline, &options())
            }));
            match run {
                Err(_) => {
                    assert!(fires, "{fail} {point:?}: the fault fired after the refusal");
                    fake.element = None;
                    assert_eq!(
                        read(&record).expect("the write-ahead record").state,
                        Some(RecordState::Installing),
                        "{fail} {point:?}"
                    );
                    let next = install(&mut fake, &mut record);
                    assert_eq!(
                        next.exit,
                        Exit::Failed,
                        "{fail} {point:?}: {:#?}",
                        next.lines
                    );
                    assert!(
                        next.lines.iter().any(|l| l.contains("row 3")),
                        "{fail} {point:?}: {:#?}",
                        next.lines
                    );
                    assert!(read(&record).is_none(), "{fail} {point:?}");
                    assert!(crossfx_devnodes(&fake).is_empty(), "{fail} {point:?}");
                    // Only the stage fault may leave E1's one unused package (rev 2 §3.2.4).
                    if point != FaultPoint::Stage {
                        assert!(fake.store.is_empty(), "{fail} {point:?}: {:?}", fake.store);
                    }
                }
                Ok(report) => {
                    assert!(!fires, "{fail} {point:?}: the fault did not fire");
                    assert_eq!(report.exit, Exit::Failed, "{fail} {point:?}");
                    assert!(
                        !report.lines.iter().any(|l| l.contains("CI fault injected")),
                        "{fail} {point:?}"
                    );
                    assert!(read(&record).is_none(), "{fail} {point:?}: no record");
                    assert!(crossfx_devnodes(&fake).is_empty(), "{fail} {point:?}");
                    assert!(fake.store.is_empty(), "{fail} {point:?}: {:?}", fake.store);
                }
            }
        }
    }
}

/// A call that fails is no crash point: the decorator passes the failure on, and the run undoes
/// itself as it would without it.
#[test]
fn t_c5_a_failed_call_is_not_a_crash_point() {
    let mut fake = Fake::new();
    fake.fail = Some("!register");
    let mut record = FakeRecord::default();
    let deadline = deadline(&fake);
    let report = {
        let mut faulting = ci::Faulting::new(&mut fake, FaultPoint::Register, abort);
        engine::install(&mut faulting, &mut record, &deadline, &options())
    };
    assert_eq!(report.exit, Exit::Failed, "{:#?}", report.lines);
    assert!(read(&record).is_none());
    assert!(crossfx_devnodes(&fake).is_empty());
}

fn server_install(
    ends: InstallEnds,
    workstation: Option<bool>,
    accept: bool,
) -> (Fake, FakeRecord, Report) {
    let mut fake = Fake::new();
    fake.platform.workstation = workstation;
    fake.install_ends = ends;
    let mut record = FakeRecord::default();
    let report = install_with(
        &mut fake,
        &mut record,
        &Options {
            server_accept: accept,
            ..options()
        },
    );
    (fake, record, report)
}

/// T-C0's branch A: with the acceptance, a server's problem code 52 or 39 commits the install,
/// the endpoint check skipped and said so; without it, or on a workstation, or with any other
/// problem code, E5 fails and the run is undone as before.
#[test]
fn t_c0_branch_a_accepts_the_servers_problem_codes_only() {
    for code in ci::SERVER_PROBLEMS {
        let (fake, record, report) =
            server_install(InstallEnds::NotLoaded(code), Some(false), true);
        assert_eq!(report.exit, Exit::Changed, "{code}: {:#?}", report.lines);
        assert!(
            report
                .lines
                .iter()
                .any(|l| l.contains(&format!("problem code {code}"))
                    && l.contains("ci-server-accept")),
            "{:#?}",
            report.lines
        );
        assert!(
            report
                .lines
                .iter()
                .any(|l| l.contains("the endpoint check is skipped")),
            "{:#?}",
            report.lines
        );
        assert_eq!(read(&record).unwrap().state, Some(RecordState::Installed));
        assert_eq!(crossfx_devnodes(&fake).len(), 1);
        assert!(
            !fake.calls.iter().any(|c| c.starts_with("wait-endpoint")),
            "no endpoint is waited for"
        );
    }
    for (ends, workstation, accept) in [
        (InstallEnds::NotLoaded(52), Some(false), false),
        (InstallEnds::NotLoaded(52), Some(true), true),
        (InstallEnds::NotLoaded(52), None, true),
        (InstallEnds::NotLoaded(28), Some(false), true),
        (InstallEnds::Code10, Some(false), true),
    ] {
        let (fake, record, report) = server_install(ends, workstation, accept);
        assert_eq!(
            report.exit,
            Exit::Failed,
            "{ends:?} {workstation:?} {accept}: {:#?}",
            report.lines
        );
        assert!(
            report
                .lines
                .iter()
                .any(|l| l.contains("did not start (problem code")),
            "the probe's line: {:#?}",
            report.lines
        );
        assert!(!report.lines.iter().any(|l| l.contains("ci-server-accept")));
        assert!(read(&record).is_none());
        assert!(crossfx_devnodes(&fake).is_empty());
    }
}

/// The acceptance leaves E5's other checks in place: a driver that is not FxSound's `fxvad.inf`
/// is refused on a server as everywhere.
#[test]
fn t_c0_branch_a_still_checks_the_bound_driver() {
    let mut fake = Fake::new();
    fake.platform.workstation = Some(false);
    fake.install_ends = InstallEnds::NotLoaded(52);
    let devnode = DevnodeInfo {
        instance_id: r"ROOT\MEDIA\0000".into(),
        kind: DriverKind::Fxvad,
        service: None,
        hardware_ids: vec![fxvad::HARDWARE_ID.into()],
        present: true,
        started: false,
        problem: Some(52),
        driver: None,
        install_date: None,
        first_install_date: None,
        tag: TagState::Absent,
        endpoint_disabled: false,
        render_endpoint: false,
    };
    // No driver bound: not accepted.
    assert_eq!(ci::server_accepts(true, &fake.platform, &devnode), None);
    let bound = DevnodeInfo {
        driver: Some(BoundDriver {
            inf_path: "oem7.inf".into(),
            original_name: Some("other.inf".into()),
            provider: Some("Someone".into()),
            ver: Some(fake::bundle()),
        }),
        ..devnode.clone()
    };
    assert_eq!(ci::server_accepts(true, &fake.platform, &bound), Some(52));
    assert_eq!(ci::server_accepts(false, &fake.platform, &bound), None);
    let absent = DevnodeInfo {
        present: false,
        ..bound.clone()
    };
    assert_eq!(ci::server_accepts(true, &fake.platform, &absent), None);
}

fn tool_facts() -> ToolFacts {
    ToolFacts {
        github_actions: Some("true".into()),
        runner_environment: Some("github-hosted".into()),
        fxsound_product: ProductQuery::NotInstalled,
        fxsound_process: false,
        devnodes: Vec::new(),
    }
}

/// T-C6's tool (rev 2 §6.3, R29): every guard refuses on its own.
#[test]
fn t_c6_the_foreign_devnode_tool_refuses_off_a_clean_hosted_runner() {
    assert_eq!(ci::foreign_devnode_guard(&tool_facts()), Ok(()));
    let mut other = Fake::new();
    other.add_other(r"ROOT\MEDIA\0003", false);
    let refused = [
        ToolFacts {
            github_actions: None,
            ..tool_facts()
        },
        ToolFacts {
            github_actions: Some("TRUE".into()),
            ..tool_facts()
        },
        ToolFacts {
            runner_environment: Some("self-hosted".into()),
            ..tool_facts()
        },
        ToolFacts {
            runner_environment: None,
            ..tool_facts()
        },
        ToolFacts {
            fxsound_product: ProductQuery::Installed,
            ..tool_facts()
        },
        ToolFacts {
            fxsound_product: ProductQuery::PerUserOnly,
            ..tool_facts()
        },
        ToolFacts {
            fxsound_product: ProductQuery::Failed(1603),
            ..tool_facts()
        },
        ToolFacts {
            fxsound_process: true,
            ..tool_facts()
        },
        ToolFacts {
            devnodes: other.devnodes.clone(),
            ..tool_facts()
        },
    ];
    for facts in refused {
        assert!(ci::foreign_devnode_guard(&facts).is_err(), "{facts:?}");
    }
}

/// The tool removes only the instance it recorded, and only while it is still its: no driver, no
/// tag, the one hardware id.
#[test]
fn t_c6_the_tool_removes_only_the_instance_it_created() {
    let created = r"ROOT\MEDIA\0007";
    let mine = DevnodeInfo {
        instance_id: created.into(),
        kind: DriverKind::Fxvad,
        service: None,
        hardware_ids: vec![fxvad::HARDWARE_ID.into()],
        present: true,
        started: false,
        problem: Some(28),
        driver: None,
        install_date: None,
        first_install_date: None,
        tag: TagState::Absent,
        endpoint_disabled: false,
        render_endpoint: false,
    };
    assert_eq!(ci::removable_foreign_devnode(created, &mine), Ok(()));
    assert_eq!(
        ci::removable_foreign_devnode(&created.to_ascii_lowercase(), &mine),
        Ok(())
    );
    let mut other = Fake::new();
    other.add_other(created, true);
    let refused = [
        (r"ROOT\MEDIA\0008", mine.clone()),
        (created, other.devnodes[0].clone()),
        (
            created,
            DevnodeInfo {
                tag: TagState::Unreadable,
                ..mine.clone()
            },
        ),
        (
            created,
            DevnodeInfo {
                hardware_ids: vec![fxvad::HARDWARE_ID.into(), "ROOT\\OTHER".into()],
                ..mine.clone()
            },
        ),
    ];
    for (recorded, devnode) in refused {
        assert!(
            ci::removable_foreign_devnode(recorded, &devnode).is_err(),
            "{recorded} {devnode:?}"
        );
    }
}

/// The legs' copy of the CI-only rules (`payload-checks.ps1`, which `driver-legs.ps1` and
/// `build-windows.ps1` dot-source) is this crate's: the crash points, the fault's exit code, the
/// marker, the two flags, and the lines the probe's branch is read from, as the engine says them.
#[test]
fn the_legs_read_the_helpers_own_constants_and_lines() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/windows/payload-checks.ps1");
    let text = std::fs::read_to_string(&path).expect("payload-checks.ps1");
    let points = FaultPoint::ALL
        .map(|p| format!("'{}'", p.name()))
        .join(", ");
    assert!(text.contains(&format!("$CiFaultPoints = @({points})")));
    assert!(text.contains(&format!("$CiFaultExit = {}", ci::FAULT_EXIT)));
    assert!(text.contains("$CiOnlyMarker = 'CROSSFX_CI_ONLY_HELPER'"));
    for flag in [ci::FAULT_FLAG, ci::PROBE_FLAG] {
        assert!(text.contains(&format!(
            "@{{ Flag = '{flag}'; Arguments = 'install {flag} "
        )));
    }
    for (fail, line, pattern) in [
        (
            "!stage",
            "E1: the package was not staged: ",
            "'(?m)^E1: the package was not staged: (.*)$'",
        ),
        (
            "!install",
            "E4: the driver could not be installed: ",
            "'(?m)^E4: the driver could not be installed: (.*)$'",
        ),
    ] {
        let mut fake = Fake::new();
        fake.fail = Some(fail);
        let mut record = FakeRecord::default();
        let report = install(&mut fake, &mut record);
        assert!(
            report.lines.iter().any(|l| l.starts_with(line)),
            "{fail}: {:#?}",
            report.lines
        );
        assert!(text.contains(pattern), "payload-checks.ps1: {pattern}");
    }
    let (_, _, report) = server_install(InstallEnds::NotLoaded(52), Some(false), false);
    assert!(
        report
            .lines
            .iter()
            .any(|l| l.starts_with("E5: ") && l.ends_with(" did not start (problem code 52)"))
    );
    assert!(text.contains(r"'(?m)^E5: \S+ did not start \(problem code (\d+)\)'"));
}
