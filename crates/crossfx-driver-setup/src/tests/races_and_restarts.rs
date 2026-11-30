//! The rows fix round 1 of wave 2 added (T-U4, T-U5, T-U25 on the fake system):
//!
//! - two runs at once (pb1, pc1): a run decides a change on facts read before the single-run
//!   lock, then waits for it while another run finishes; it must act on the facts read under the
//!   lock — the fake's [`Hook`] is that other run, applied inside `begin_change`;
//! - an interrupted install met by `remove` and `forget` (pc2): row 3 runs first;
//! - an install that waited for a restart (pc4–pc6): committed once the devnode works, never
//!   "repaired" while the restart is pending, its staged package kept until the binding is known;
//! - an abort in E6's settle window (pc7): the install is committed already.

use std::cell::RefCell;
use std::rc::Rc;

use super::*;
use crate::fake::{Hook, SwapIn};

/// The machine a finished run left: its devices, store, endpoints and defaults, and its record.
struct Left {
    fake: Fake,
    values: std::collections::BTreeMap<String, RegValue>,
}

/// A full install with `RUN_ID` on a clean machine.
fn finished_install() -> Left {
    let mut fake = Fake::new();
    let mut record = FakeRecord::default();
    let run = Options {
        record_id: Some(RUN_ID.into()),
        ..options()
    };
    assert_eq!(
        install_with(&mut fake, &mut record, &run).exit,
        Exit::Changed
    );
    Left {
        fake,
        values: record.values,
    }
}

/// A hook that makes `fake` and its record what `left` describes, as another run would while
/// this one waits for the lock.
fn becomes(left: Left, swap: &SwapIn) -> Hook {
    let swap = Rc::clone(swap);
    Hook(Box::new(move |fake: &mut Fake| {
        fake.devnodes = left.fake.devnodes;
        fake.store = left.fake.store;
        fake.endpoints = left.fake.endpoints;
        fake.defaults = left.fake.defaults;
        fake.next_instance = left.fake.next_instance;
        fake.next_oem = left.fake.next_oem;
        fake.product = left.fake.product;
        *swap.borrow_mut() = Some(left.values);
    }))
}

fn swapping() -> (FakeRecord, SwapIn) {
    let swap = Rc::new(RefCell::new(None));
    let record = FakeRecord {
        swap_in: Some(Rc::clone(&swap)),
        ..FakeRecord::default()
    };
    (record, swap)
}

// ---- pb1, pc1: two runs at once -------------------------------------------------------------------

#[test]
fn a_second_install_that_waited_for_the_lock_decides_again_and_creates_no_second_device() {
    // Run B read a clean machine (row 11) before run A began; A installed while B waited.
    let mut b = Fake::new();
    b.next_guid = 50;
    let (mut b_record, swap) = swapping();
    b.on_begin = Some(becomes(finished_install(), &swap));
    let report = install(&mut b, &mut b_record);
    assert_eq!(report.exit, Exit::Nothing, "{:#?}", report.lines);
    assert!(report.lines.iter().any(|l| l.starts_with("row 6")));
    assert_eq!(
        crossfx_devnodes(&b).len(),
        1,
        "one CrossFX device, never two"
    );
    assert!(!b.changes().iter().any(|c| c.starts_with("!create")));
    let kept = read(&b_record).unwrap();
    assert_eq!(kept.record_id, RUN_ID, "the first run's RecordId stays");
    assert_eq!(kept.state, Some(RecordState::Installed));
}

#[test]
fn a_recovery_decided_before_the_lock_never_undoes_the_run_that_then_committed() {
    // Run A stopped after DIF_REGISTERDEVICE as B read the facts (row 3 would undo it); A was
    // in fact still running and committed while B waited for the lock.
    let mut b = Fake::new();
    b.crash_after = Some("!register");
    let mut crashed = FakeRecord::default();
    let run = Options {
        record_id: Some(RUN_ID.into()),
        ..options()
    };
    let _ = catch_unwind(AssertUnwindSafe(|| {
        install_with(&mut b, &mut crashed, &run)
    }));
    b.crash_after = None;
    b.element = None;
    b.calls.clear();
    b.outcome.clear();
    assert_eq!(read(&crashed).unwrap().state, Some(RecordState::Installing));
    let (mut b_record, swap) = swapping();
    b_record.values = crashed.values;
    assert_eq!(
        decide_on(&mut b, &b_record, false).steps.first(),
        Some(&Step::Recover),
        "before the lock, B would undo A's run"
    );
    b.on_begin = Some(becomes(finished_install(), &swap));
    let report = install(&mut b, &mut b_record);
    assert_eq!(report.exit, Exit::Nothing, "{:#?}", report.lines);
    assert!(
        !b.changes()
            .iter()
            .any(|c| c.starts_with("!uninstall-device") || c.starts_with("!uninstall-package")),
        "{:?}",
        b.changes()
    );
    assert_eq!(crossfx_devnodes(&b).len(), 1);
    assert!(crossfx_devnodes(&b)[0].working());
    assert_eq!(read(&b_record).unwrap().record_id, RUN_ID);
}

#[test]
fn a_remove_that_waited_for_the_lock_sees_fxsound_installed_meanwhile() {
    let (mut fake, mut record) = installed();
    fake.on_begin = Some(Hook(Box::new(|f: &mut Fake| {
        f.product = ProductQuery::Installed;
    })));
    let report = remove_with(&mut fake, &mut record, false);
    assert_eq!(report.exit, Exit::FxsoundInstalled, "{:#?}", report.lines);
    assert!(
        !fake.changes().iter().any(|c| c.starts_with("!uninstall")),
        "never remove the driver while FxSound is installed: {:?}",
        fake.changes()
    );
    assert_eq!(crossfx_devnodes(&fake).len(), 1);
}

#[test]
fn a_rollback_that_waited_for_the_lock_undoes_only_what_the_record_says_then() {
    // The .msi's rollback of run RUN_ID; meanwhile another run replaced the record (an upgrade
    // with another RecordId): nothing of it is undone.
    let mut fake = Fake::new();
    let mut first = FakeRecord::default();
    let run = Options {
        record_id: Some(RUN_ID.into()),
        ..options()
    };
    assert_eq!(
        install_with(&mut fake, &mut first, &run).exit,
        Exit::Changed
    );
    fake.calls.clear();
    let (mut record, swap) = swapping();
    record.values = first.values.clone();
    let mut other = first.values.clone();
    other.insert(
        fxvad::value::RECORD_ID.into(),
        RegValue::Sz("{BBBBBBBB-0000-4000-8000-000000000002}".into()),
    );
    *swap.borrow_mut() = None;
    let swap_for_hook = Rc::clone(&swap);
    fake.on_begin = Some(Hook(Box::new(move |_: &mut Fake| {
        *swap_for_hook.borrow_mut() = Some(other);
    })));
    let deadline = Deadline::new(fake.clock(), engine::REMOVE_LIMIT);
    let report = engine::rollback(&mut fake, &mut record, &deadline, &run);
    assert_eq!(report.exit, Exit::Nothing, "{:#?}", report.lines);
    assert!(fake.changes().is_empty(), "{:?}", fake.changes());
    assert_eq!(crossfx_devnodes(&fake).len(), 1);
}

// ---- pc2: remove and forget after an interrupted install -----------------------------------------

/// An install with `RUN_ID` that stopped after `point`.
fn interrupted(point: &'static str) -> (Fake, FakeRecord) {
    let mut fake = Fake::new();
    fake.crash_after = Some(point);
    let mut record = FakeRecord::default();
    let run = Options {
        record_id: Some(RUN_ID.into()),
        ..options()
    };
    let crashed = catch_unwind(AssertUnwindSafe(|| {
        install_with(&mut fake, &mut record, &run)
    }));
    assert!(crashed.is_err(), "{point}: the run aborted");
    fake.crash_after = None;
    fake.element = None;
    fake.calls.clear();
    fake.outcome.clear();
    assert_eq!(
        read(&record).unwrap().state,
        Some(RecordState::Installing),
        "{point}"
    );
    (fake, record)
}

#[test]
fn remove_undoes_an_interrupted_install_before_r2() {
    for point in ["!register", "!tag"] {
        let (mut fake, mut record) = interrupted(point);
        assert_eq!(
            crossfx_devnodes(&fake).len(),
            1,
            "{point}: a devnode was left"
        );
        // The uninstaller's dry run says there is something to remove.
        let dry = remove_with(&mut fake, &mut record, true);
        assert_eq!(dry.exit, Exit::Changed, "{point}: {:#?}", dry.lines);
        assert!(fake.changes().is_empty());
        let report = remove_with(&mut fake, &mut record, false);
        assert_eq!(report.exit, Exit::Changed, "{point}: {:#?}", report.lines);
        assert!(report.lines.iter().any(|l| l.contains("row 3")), "{point}");
        assert!(
            crossfx_devnodes(&fake).is_empty(),
            "{point}: no orphaned ROOT\\FXVAD devnode"
        );
        assert!(fake.store.is_empty(), "{point}: its package went");
        assert!(record.values.is_empty(), "{point}");
        // A later CrossFX can install its driver again.
        let again = install(&mut fake, &mut record);
        assert_eq!(again.exit, Exit::Changed, "{point}: {:#?}", again.lines);
    }
}

#[test]
fn forget_undoes_an_interrupted_install_before_it_deletes_the_record() {
    for point in ["!register", "!tag"] {
        let (mut fake, mut record) = interrupted(point);
        let deadline = Deadline::new(fake.clock(), engine::REMOVE_LIMIT);
        let report = engine::forget(&mut fake, &mut record, &deadline, &options());
        assert_eq!(report.exit, Exit::Changed, "{point}: {:#?}", report.lines);
        assert!(crossfx_devnodes(&fake).is_empty(), "{point}");
        assert!(record.values.is_empty(), "{point}");
    }
}

#[test]
fn r1_keeps_the_record_of_an_interrupted_install() {
    let (mut fake, mut record) = interrupted("!register");
    fake.product = ProductQuery::Installed;
    let values = record.values.clone();
    let report = remove_with(&mut fake, &mut record, false);
    assert_eq!(report.exit, Exit::FxsoundInstalled, "{:#?}", report.lines);
    assert_eq!(record.values, values, "the record is the only evidence");
    assert!(fake.changes().is_empty());
    let deadline = Deadline::new(fake.clock(), engine::REMOVE_LIMIT);
    let report = engine::forget(&mut fake, &mut record, &deadline, &options());
    assert_eq!(report.exit, Exit::FxsoundInstalled);
    assert_eq!(record.values, values);
    // Once FxSound is gone, the next run undoes it.
    fake.product = ProductQuery::NotInstalled;
    assert_eq!(
        remove_with(&mut fake, &mut record, false).exit,
        Exit::Changed
    );
    assert!(crossfx_devnodes(&fake).is_empty());
}

// ---- pc4, pc5, pc6: an install that waited for a restart -------------------------------------------

/// An exit-30 install.
fn waiting_for_a_restart() -> (Fake, FakeRecord, String) {
    let mut fake = Fake::new();
    fake.install_ends = InstallEnds::Reboot;
    let mut record = FakeRecord::default();
    assert_eq!(install(&mut fake, &mut record).exit, Exit::RestartNeeded);
    let instance = read(&record).unwrap().device_instance_id.unwrap();
    fake.calls.clear();
    fake.outcome.clear();
    (fake, record, instance)
}

/// The restart: the device starts; Windows set its install dates anew.
fn restart(fake: &mut Fake, instance: &str) {
    let d = fake.devnode_mut(instance).unwrap();
    d.started = true;
    d.problem = None;
    d.render_endpoint = true;
    d.install_date = Some(d.install_date.unwrap_or(0) + 777);
    d.first_install_date = Some(d.first_install_date.unwrap_or(0) + 777);
}

#[test]
fn before_the_restart_a_second_setup_changes_nothing_and_says_restart() {
    let (mut fake, mut record, _) = waiting_for_a_restart();
    let decision = decide_on(&mut fake, &record, false);
    assert_eq!(decision.summary_exit(), Exit::RestartNeeded);
    assert!(matches!(decision.action, Action::Nothing { row: 6, .. }));
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::RestartNeeded, "{:#?}", report.lines);
    assert_eq!(
        fake.changes(),
        vec![format!("!outcome {}", Exit::RestartNeeded.code())],
        "no second install, no E0b: only the outcome (still 30, so R11 sees it)"
    );
    assert_eq!(
        read(&record).unwrap().state,
        Some(RecordState::RebootPending)
    );
}

#[test]
fn after_the_restart_the_install_is_committed_with_the_live_dates() {
    let (mut fake, mut record, instance) = waiting_for_a_restart();
    restart(&mut fake, &instance);
    let live = fake.devnode_mut(&instance).unwrap().clone();
    // plan reports the commit, and the dry run compares with the committed facts (no exit 4).
    let decision = decide_on(&mut fake, &record, false);
    assert_eq!(decision.steps, vec![Step::CommitRestart]);
    assert_eq!(
        remove_with(&mut fake, &mut record, true).exit,
        Exit::Changed
    );
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::Nothing, "{:#?}", report.lines);
    let committed = read(&record).unwrap();
    assert_eq!(committed.state, Some(RecordState::Installed));
    assert_eq!(committed.device_first_install_date, live.first_install_date);
    assert_eq!(committed.device_install_date, live.install_date);
    let d = fake.devnode_mut(&instance).unwrap().clone();
    let TagState::Read(tag) = &d.tag else {
        panic!("tagged")
    };
    assert_eq!(tag.first_install_date, live.first_install_date, "pid 9");
    // Without the record (R1 deleted it, say), the tag alone still names CrossFX's device.
    assert_eq!(d.ownership(None), fxvad::Ownership::CrossFx);
}

#[test]
fn remove_after_the_restart_commits_then_removes() {
    let (mut fake, mut record, instance) = waiting_for_a_restart();
    restart(&mut fake, &instance);
    let report = remove_with(&mut fake, &mut record, false);
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    assert!(crossfx_devnodes(&fake).is_empty());
    assert!(record.values.is_empty());
}

#[test]
fn a_restart_request_keeps_the_staged_package_while_the_binding_is_unknown() {
    let mut fake = Fake::new();
    fake.install_ends = InstallEnds::Reboot;
    fake.reboot_binds_nothing = true;
    let mut record = FakeRecord::default();
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::RestartNeeded, "{:#?}", report.lines);
    assert!(
        !fake
            .changes()
            .iter()
            .any(|c| c.starts_with("!uninstall-package")),
        "{:?}",
        fake.changes()
    );
    assert_eq!(fake.store.len(), 1);
    assert_eq!(read(&record).unwrap().packages.len(), 1);
}

// ---- pc7: an abort in E6's settle window -------------------------------------------------------------

#[test]
fn an_abort_in_the_settle_window_leaves_a_committed_install() {
    let mut fake = Fake::new();
    fake.crash_after = Some("!set-default");
    let mut record = FakeRecord::default();
    let crashed = catch_unwind(AssertUnwindSafe(|| install(&mut fake, &mut record)));
    assert!(crashed.is_err());
    fake.crash_after = None;
    fake.calls.clear();
    let left = read(&record).unwrap();
    assert_eq!(left.state, Some(RecordState::Installed));
    // DefaultsRestore still says what E0b wrote, for the engine's one-shot.
    assert_eq!(left.defaults_restore, Some(DefaultsRestore::Pending));
    let d = crossfx_devnodes(&fake)[0].clone();
    let TagState::Read(tag) = &d.tag else {
        panic!("tagged")
    };
    assert_eq!(tag.first_install_date, d.first_install_date);
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::Nothing, "{:#?}", report.lines);
    assert!(
        !fake.changes().iter().any(|c| c.starts_with("!uninstall")),
        "the working install is never undone"
    );
    assert_eq!(crossfx_devnodes(&fake).len(), 1);
}

// ---- pb4: only a per-machine registration of FxSound's UpgradeCode counts ------------------------

#[test]
fn the_product_check_counts_only_per_machine_registrations() {
    use crate::facts::{MachineRegistration as M, product_query};
    assert_eq!(product_query(None, &[]), ProductQuery::NotInstalled);
    assert_eq!(product_query(Some(1610), &[]), ProductQuery::Failed(1610));
    assert_eq!(
        product_query(None, &[M::Registered]),
        ProductQuery::Installed
    );
    assert_eq!(
        product_query(None, &[M::NotPerMachine, M::Registered]),
        ProductQuery::Installed
    );
    assert_eq!(
        product_query(None, &[M::NotPerMachine]),
        ProductQuery::PerUserOnly
    );
    // A query that failed counts as installed (fail closed), unless a registration was found.
    assert_eq!(
        product_query(None, &[M::NotPerMachine, M::Failed(5)]),
        ProductQuery::Failed(5)
    );
}

#[test]
fn a_per_user_registration_neither_blocks_the_install_nor_keeps_the_device_at_uninstall() {
    let mut fake = Fake::new();
    fake.product = ProductQuery::PerUserOnly;
    let mut record = FakeRecord::default();
    assert_eq!(install(&mut fake, &mut record).exit, Exit::Changed);
    let f = facts(&mut fake, &record);
    assert!(!f.fxsound.installed_for_install());
    assert_eq!(
        remove_with(&mut fake, &mut record, false).exit,
        Exit::Changed
    );
    assert!(crossfx_devnodes(&fake).is_empty());
}

// ---- r2 (fix round 2): the watchdog never runs the place check ------------------------------------

/// The text of a function in `source`, from its signature to the first `end` after it (its closing
/// brace at its own indentation).
fn body_of<'a>(source: &'a str, signature: &str, end: &str) -> &'a str {
    let start = source
        .find(signature)
        .unwrap_or_else(|| panic!("{signature} is in the source"));
    let rest = &source[start..];
    let stop = rest.find(end).expect("the function ends");
    &rest[..stop]
}

#[test]
fn the_watchdog_reads_only_the_kept_place_verdict() {
    // A Windows checkout may have CRLF line ends (core.autocrlf).
    let win = &include_str!("../win.rs").replace("\r\n", "\n");
    let watchdog_write = body_of(win, "pub fn write_outcome_now(code: u32)", "\n}\n");
    for call in ["check_place", "decide_place", "write_outcome("] {
        assert!(
            !watchdog_write.contains(call),
            "write_outcome_now calls {call}:\n{watchdog_write}"
        );
    }
    assert!(
        watchdog_write.contains("PLACE.passed()"),
        "{watchdog_write}"
    );
    // begin_change records its own check's verdict.
    let begin = body_of(
        win,
        "fn begin_change(&mut self, remaining: Duration)",
        "\n    }\n",
    );
    assert!(begin.contains("PLACE.record(image.is_ok())"), "{begin}");

    // The install verb decides the place before it arms the watchdog.
    let lib = include_str!("../lib.rs").replace("\r\n", "\n");
    let install = &lib[lib.find("Command::Install {").expect("the install arm")..];
    let decided = install.find("win::decide_place()").expect("decided");
    let armed = install.find("Watchdog::arm(").expect("armed");
    assert!(
        decided < armed,
        "the place is decided before the watchdog is armed"
    );
}
