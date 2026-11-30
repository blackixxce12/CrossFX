//! T-U32's helper rows: the default devices at the first installation (driver design rev 3 §3.2
//! item 9, §3.7, D28; scope fix rounds 1–4), on the fake system. The engine's start-time one-shot
//! has its own rows in `crossfx-audio` (`wasapi/tests/coexistence.rs`); here the record it reads is
//! checked to be the one the helper writes.

use super::*;
use crate::defaults::{self, Context};
use crate::os::SessionUser;
use crossfx_core::fxvad::DefaultsBefore;

/// The elevating administrator of an over-the-shoulder elevation.
const ADMIN_SID: &str = "S-1-5-21-1-2-3-500";

fn first_install(fake: &mut Fake, context: Context) -> (Report, RecordData) {
    let mut record = FakeRecord::default();
    let report = install_with(
        fake,
        &mut record,
        &Options {
            defaults: context,
            ..options()
        },
    );
    let read = read(&record).expect("a record");
    (report, read)
}

fn msi(user: Option<&str>) -> Context {
    Context::Msi {
        user: user.map(str::to_owned),
    }
}

/// The defaults the fake machine has before the install.
fn as_read() -> DefaultsBefore {
    let mut before = DefaultsBefore::default();
    before.set(Role::Console, Some(fake::SPEAKERS.into()));
    before.set(Role::Multimedia, Some(fake::SPEAKERS.into()));
    before.set(Role::Communications, Some(fake::HEADSET.into()));
    before
}

fn new_endpoint(fake: &Fake) -> String {
    fake::endpoint_of_devnode(&crossfx_devnodes(fake)[0].instance_id)
}

fn said(report: &Report, needle: &str) -> bool {
    report.lines.iter().any(|l| l.contains(needle))
}

fn set_defaults(fake: &Fake) -> Vec<String> {
    fake.changes()
        .into_iter()
        .filter(|c| c.starts_with("!set-default"))
        .collect()
}

fn on_old_devices(fake: &Fake) {
    assert_eq!(fake.default_of(Role::Console), Some(fake::SPEAKERS));
    assert_eq!(fake.default_of(Role::Multimedia), Some(fake::SPEAKERS));
    assert_eq!(fake.default_of(Role::Communications), Some(fake::HEADSET));
}

#[test]
fn all_three_roles_moved_are_put_back_after_the_settle_window() {
    let mut fake = Fake::new();
    let (report, record) = first_install(&mut fake, Context::Inno);
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    on_old_devices(&fake);
    assert_eq!(record.defaults_before, Some(as_read()));
    assert_eq!(record.defaults_user.as_deref(), Some(fake::OWNER_SID));
    assert_eq!(record.defaults_restore, Some(DefaultsRestore::Done));
    assert_eq!(record.defaults_moved, Some(Role::ALL.to_vec()));
    assert_eq!(record.defaults_restored, Some(Role::ALL.to_vec()));
    // E0 reads before anything changes; the settle window (2 s, at most 15 s) comes after E4 and
    // before any put-back; communications is put back too.
    let position = |prefix: &str| {
        fake.calls
            .iter()
            .position(|c| c.starts_with(prefix))
            .unwrap_or_else(|| panic!("{prefix} in {:#?}", fake.calls))
    };
    assert!(position("default console") < position("!stage"));
    assert!(position("!install") < position("settle"));
    assert!(position("settle") < position("!set-default"));
    assert!(fake.calls.contains(&"settle 2s 15s".to_owned()));
    assert_eq!(
        set_defaults(&fake),
        [
            format!("!set-default console {}", fake::SPEAKERS),
            format!("!set-default multimedia {}", fake::SPEAKERS),
            format!("!set-default communications {}", fake::HEADSET),
        ]
    );
    assert!(said(
        &report,
        "defaults_moved=console,multimedia,communications"
    ));
    assert!(said(
        &report,
        "defaults_restored=console,multimedia,communications"
    ));
    assert_eq!(defaults::SETTLE_QUIET, Duration::from_secs(2));
    assert_eq!(defaults::SETTLE_BOUND, Duration::from_secs(15));
}

#[test]
fn a_roles_old_device_gone_keeps_that_role_and_logs_it() {
    let mut fake = Fake::new();
    // The headset is unplugged by E6.
    fake.endpoints.insert(fake::HEADSET.into(), false);
    let (report, record) = first_install(&mut fake, Context::Inno);
    assert_eq!(report.exit, Exit::Changed);
    let endpoint = new_endpoint(&fake);
    assert_eq!(
        fake.default_of(Role::Communications),
        Some(endpoint.as_str())
    );
    assert_eq!(fake.default_of(Role::Console), Some(fake::SPEAKERS));
    assert!(
        said(&report, "role_kept_on_fxvad communications"),
        "{:#?}",
        report.lines
    );
    assert_eq!(record.defaults_restore, Some(DefaultsRestore::Pending));
    assert_eq!(record.defaults_moved, Some(Role::ALL.to_vec()));
    assert_eq!(
        record.defaults_restored,
        Some(vec![Role::Console, Role::Multimedia])
    );
    // The record still names the old device: the one-shot's first choice if it comes back.
    assert_eq!(record.defaults_before, Some(as_read()));
}

#[test]
fn a_role_with_no_default_before_is_kept_and_pending() {
    let mut fake = Fake::new();
    fake.set_default_of(Role::Communications, None);
    let (report, record) = first_install(&mut fake, Context::Inno);
    assert!(said(&report, "role_kept_on_fxvad communications"));
    assert_eq!(record.defaults_restore, Some(DefaultsRestore::Pending));
    assert_eq!(
        record
            .defaults_before
            .as_ref()
            .unwrap()
            .get(Role::Communications),
        None
    );
    assert_eq!(set_defaults(&fake).len(), 2);
}

#[test]
fn no_role_moved_changes_nothing_and_is_done() {
    let mut fake = Fake::new();
    fake.move_on_arrival.clear();
    let (report, record) = first_install(&mut fake, Context::Inno);
    assert_eq!(report.exit, Exit::Changed);
    assert!(set_defaults(&fake).is_empty());
    on_old_devices(&fake);
    assert_eq!(record.defaults_restore, Some(DefaultsRestore::Done));
    assert_eq!(record.defaults_moved, Some(vec![]));
    assert_eq!(record.defaults_restored, Some(vec![]));
    assert!(said(&report, "defaults_moved=none"));
}

#[test]
fn a_role_windows_moves_during_the_settle_window_is_put_back_too() {
    let mut fake = Fake::new();
    fake.move_on_arrival = vec![Role::Console];
    fake.move_in_settle = vec![Role::Multimedia, Role::Communications];
    let (_, record) = first_install(&mut fake, Context::Inno);
    on_old_devices(&fake);
    assert_eq!(record.defaults_restore, Some(DefaultsRestore::Done));
    assert_eq!(record.defaults_moved, Some(Role::ALL.to_vec()));
}

#[test]
fn a_settle_window_ended_by_its_bound_is_logged_and_the_roles_are_read_then() {
    let mut fake = Fake::new();
    fake.settles = false;
    let (report, record) = first_install(&mut fake, Context::Inno);
    assert!(
        said(&report, "still changing after 15s"),
        "{:#?}",
        report.lines
    );
    on_old_devices(&fake);
    assert_eq!(record.defaults_restore, Some(DefaultsRestore::Done));
}

#[test]
fn exit_30_restores_nothing_and_leaves_it_pending() {
    let mut fake = Fake::new();
    fake.install_ends = InstallEnds::Reboot;
    let mut store = FakeRecord::default();
    let report = install(&mut fake, &mut store);
    assert_eq!(report.exit, Exit::RestartNeeded);
    let record = read(&store).unwrap();
    assert!(set_defaults(&fake).is_empty());
    assert!(!fake.calls.iter().any(|c| c.starts_with("settle")));
    assert_eq!(record.defaults_restore, Some(DefaultsRestore::Pending));
    assert_eq!(record.defaults_before, Some(as_read()));
    assert_eq!(record.defaults_user.as_deref(), Some(fake::OWNER_SID));
    assert_eq!(record.defaults_moved, None);
    assert_eq!(record.defaults_restored, None);
    // `plan --json` says the run did not look.
    let (facts, decision) = engine::plan(&mut fake, &store, false).unwrap();
    let json = crate::json::plan(&facts, &decision, "CrossFX 1.1.0");
    assert_eq!(json["last_run"]["defaults_moved"], serde_json::Value::Null);
    assert_eq!(
        json["last_run"]["defaults_restored"],
        serde_json::Value::Null
    );
    assert_eq!(json["last_run"]["defaults_restore"], "pending");
}

#[test]
fn a_restore_that_did_not_take_is_pending() {
    let mut fake = Fake::new();
    fake.restore_ignored = vec![Role::Communications];
    let (report, record) = first_install(&mut fake, Context::Inno);
    assert!(
        said(&report, "communications default did not stay"),
        "{:#?}",
        report.lines
    );
    assert_eq!(record.defaults_restore, Some(DefaultsRestore::Pending));
    assert_eq!(
        record.defaults_restored,
        Some(vec![Role::Console, Role::Multimedia])
    );
}

#[test]
fn a_refused_put_back_is_pending_and_the_install_still_succeeds() {
    let mut fake = Fake::new();
    fake.fail = Some("!set-default");
    let (report, record) = first_install(&mut fake, Context::Inno);
    assert_eq!(report.exit, Exit::Changed);
    assert_eq!(record.defaults_restore, Some(DefaultsRestore::Pending));
    assert_eq!(record.defaults_restored, Some(vec![]));
    assert_eq!(crossfx_devnodes(&fake).len(), 1, "the driver stays");
}

#[test]
fn a_default_that_cannot_be_read_is_none_at_e0_and_pending_at_e6() {
    let mut fake = Fake::new();
    fake.fail = Some("default");
    let (report, record) = first_install(&mut fake, Context::Inno);
    assert_eq!(report.exit, Exit::Changed);
    assert!(said(&report, "could not be read"));
    assert!(record.defaults_before.as_ref().unwrap().is_none());
    assert_eq!(record.defaults_restore, Some(DefaultsRestore::Pending));
    assert!(set_defaults(&fake).is_empty());
}

/// Scope fix round 3 (V2-1): Inno's helper in the elevating administrator's token.
#[test]
fn an_inno_helper_in_another_users_token_records_none_and_pending() {
    for token in [Some(ADMIN_SID), None] {
        let mut fake = Fake::new();
        fake.token_user = token.map(str::to_owned);
        let (report, record) = first_install(&mut fake, Context::Inno);
        // Its own restore attempt is made, and its read-back shows every role back…
        on_old_devices(&fake);
        assert_eq!(record.defaults_restored, Some(Role::ALL.to_vec()));
        // …but that is another account's view: DefaultsBefore none, always pending.
        assert_eq!(record.defaults_user.as_deref(), Some(fake::OWNER_SID));
        assert!(
            record.defaults_before.as_ref().unwrap().is_none(),
            "{token:?}"
        );
        assert_eq!(record.defaults_restore, Some(DefaultsRestore::Pending));
        assert!(said(&report, "its view is not the user's"));
    }
}

#[test]
fn an_inno_helper_whose_token_is_the_session_user_keeps_the_rules() {
    let mut fake = Fake::new();
    // The SID's case aside, the same account.
    fake.token_user = Some(fake::OWNER_SID.to_ascii_lowercase());
    let (_, record) = first_install(&mut fake, Context::Inno);
    assert_eq!(record.defaults_before, Some(as_read()));
    assert_eq!(record.defaults_restore, Some(DefaultsRestore::Done));
    assert!(fake.calls.contains(&"session-user".to_owned()));
}

/// Scope fix round 3 (V2-2): no user account to name.
#[test]
fn no_user_account_to_name_records_none_none_pending() {
    let users = [
        SessionUser::Sid("S-1-5-18".into()),
        SessionUser::Sid("S-1-5-19".into()),
        SessionUser::Sid("S-1-5-20".into()),
        SessionUser::Sid("S-1-5-32-544".into()),
        SessionUser::Sid("S-1-5-80-1-2-3-4-5".into()),
        SessionUser::Sid("S-1-5-21".into()),
        SessionUser::Sid("not a sid".into()),
        SessionUser::Empty,
        SessionUser::Unresolved(r"DESKTOP\ghost".into()),
    ];
    for user in users {
        let mut fake = Fake::new();
        fake.token_user = Some("S-1-5-18".into());
        fake.session_user = user.clone();
        let (report, record) = first_install(&mut fake, Context::Inno);
        assert_eq!(report.exit, Exit::Changed);
        assert_eq!(record.defaults_user, None, "{user:?}");
        assert!(
            record.defaults_before.as_ref().unwrap().is_none(),
            "{user:?}"
        );
        assert_eq!(
            record.defaults_restore,
            Some(DefaultsRestore::Pending),
            "{user:?}"
        );
        // Its own restore attempt is still made.
        assert_eq!(set_defaults(&fake).len(), 3, "{user:?}");
        assert!(said(&report, "no user account to name"));
    }
}

#[test]
fn a_microsoft_entra_account_is_a_user_account() {
    let entra = "S-1-12-1-1111111111-2222222222-3333333333-4444444444";
    let mut fake = Fake::new();
    fake.session_user = SessionUser::Sid(entra.into());
    fake.token_user = Some(entra.into());
    let (_, record) = first_install(&mut fake, Context::Inno);
    assert_eq!(record.defaults_user.as_deref(), Some(entra));
    assert_eq!(record.defaults_restore, Some(DefaultsRestore::Done));
}

/// Scope fix rounds 2 and 3 (V1-1, V2-3): the `.msi`'s LocalSystem helper.
#[test]
fn the_msi_names_its_user_sid_and_is_always_pending() {
    let mut fake = Fake::new();
    // Session 0: no session user and LocalSystem's token; neither is consulted.
    fake.session_user = SessionUser::Empty;
    fake.token_user = Some("S-1-5-18".into());
    let (report, record) = first_install(&mut fake, msi(Some(fake::OWNER_SID)));
    assert_eq!(report.exit, Exit::Changed);
    assert_eq!(record.defaults_user.as_deref(), Some(fake::OWNER_SID));
    // C4 compares this with the user's own read.
    assert_eq!(record.defaults_before, Some(as_read()));
    // Its read-back shows every role back, and still: pending.
    on_old_devices(&fake);
    assert_eq!(record.defaults_restored, Some(Role::ALL.to_vec()));
    assert_eq!(record.defaults_restore, Some(DefaultsRestore::Pending));
    assert!(
        !fake
            .calls
            .iter()
            .any(|c| c == "token-user" || c == "session-user")
    );
    // A lower-case `s` is written as Windows writes it.
    let mut fake = Fake::new();
    let (_, record) = first_install(&mut fake, msi(Some("s-1-5-21-1-2-3-1001")));
    assert_eq!(record.defaults_user.as_deref(), Some(fake::OWNER_SID));
}

#[test]
fn the_msi_without_a_user_account_records_none_none_pending() {
    for user in [None, Some("S-1-5-18"), Some("S-1-5-20"), Some("garbage")] {
        let mut fake = Fake::new();
        let (_, record) = first_install(&mut fake, msi(user));
        assert_eq!(record.defaults_user, None, "{user:?}");
        assert!(
            record.defaults_before.as_ref().unwrap().is_none(),
            "{user:?}"
        );
        assert_eq!(record.defaults_restore, Some(DefaultsRestore::Pending));
    }
}

/// The `[A → C4]` bullet: if session 0's defaults are not the user's, the `.msi`'s helper moves no
/// role and records `DefaultsBefore` as none. Today's build trusts session 0 until C4.
#[test]
fn c4s_divergence_switch_moves_no_role_and_records_none() {
    const { assert!(defaults::MSI_SESSION0_IS_THE_USERS) };
    let mut fake = Fake::new();
    for user in [Some(fake::OWNER_SID), None] {
        let e0 = defaults::at_e0_with(&mut fake, &msi(user), false);
        assert!(e0.before.is_none());
        assert!(!e0.moves_roles);
        assert!(e0.always_pending);
        assert_eq!(e0.user.as_deref(), user);
        let after = defaults::after_install(
            &mut fake,
            &e0,
            r"ROOT\MEDIA\0007",
            false,
            engine::INSTALL_LIMIT,
        );
        assert_eq!(after.restore, DefaultsRestore::Pending);
        assert_eq!(after.moved, None);
    }
    assert!(fake.changes().is_empty());
    // Inno is not affected by the switch.
    let e0 = defaults::at_e0_with(&mut fake, &Context::Inno, false);
    assert!(e0.moves_roles);
    assert!(!e0.always_pending);
}

#[test]
fn too_little_time_left_skips_the_settle_window_and_leaves_it_pending() {
    let mut fake = Fake::new();
    let instance = r"ROOT\MEDIA\0003";
    fake.add_other(instance, true);
    let e0 = defaults::at_e0(&mut fake, &Context::Inno);
    let endpoint = fake::endpoint_of_devnode(instance);
    fake.endpoints.insert(endpoint.clone(), true);
    for role in Role::ALL {
        fake.set_default_of(role, Some(&endpoint));
    }
    let after = defaults::after_install(
        &mut fake,
        &e0,
        instance,
        false,
        defaults::SETTLE_MARGIN + Duration::from_secs(1),
    );
    assert_eq!(after.restore, DefaultsRestore::Pending);
    assert!(!fake.calls.iter().any(|c| c.starts_with("settle")));
    assert!(fake.changes().is_empty());
    // With 15 s left, the window is bounded by what is left after the margin, not 15 s.
    let after = defaults::after_install(
        &mut fake,
        &e0,
        instance,
        false,
        defaults::SETTLE_MARGIN + Duration::from_secs(5),
    );
    assert!(
        fake.calls.contains(&"settle 2s 5s".to_owned()),
        "{:#?}",
        fake.calls
    );
    assert_eq!(after.restore, DefaultsRestore::Done);
    on_old_devices(&fake);
}

#[test]
fn no_endpoint_yet_restores_nothing_and_is_pending() {
    let mut fake = Fake::new();
    fake.install_ends = InstallEnds::NoEndpoint;
    fake.platform.audio_services = Some(false);
    let (report, record) = first_install(&mut fake, Context::Inno);
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    assert!(set_defaults(&fake).is_empty());
    assert_eq!(record.defaults_restore, Some(DefaultsRestore::Pending));
    assert_eq!(record.defaults_moved, None);
}

/// E0b's write-ahead record already says `pending` with the user and the roles read: a run cut off
/// anywhere later leaves the roles to the engine's start-time one-shot.
#[test]
fn the_write_ahead_record_is_pending_from_e0b() {
    let mut fake = Fake::new();
    fake.crash_after = Some("!install");
    let mut record = FakeRecord::default();
    let options = options();
    let crashed = catch_unwind(AssertUnwindSafe(|| {
        install_with(&mut fake, &mut record, &options)
    }));
    assert!(crashed.is_err());
    let written = read(&record).unwrap();
    assert_eq!(written.defaults_restore, Some(DefaultsRestore::Pending));
    assert_eq!(written.defaults_user.as_deref(), Some(fake::OWNER_SID));
    assert_eq!(written.defaults_before, Some(as_read()));
    assert_eq!(written.defaults_moved, None);
    // The engine's reader reads exactly that.
    let app = fxvad::Record::from_values(|n| record.values.get(n).cloned()).unwrap();
    assert_eq!(app.defaults_restore, Some(DefaultsRestore::Pending));
    assert_eq!(app.defaults_user.as_deref(), Some(fake::OWNER_SID));
    assert_eq!(app.defaults_before, as_read());
}

/// What the engine's start-time one-shot reads is what the helper wrote, value for value.
#[test]
fn the_engine_reads_the_helpers_defaults_exactly() {
    let mut fake = Fake::new();
    fake.endpoints.insert(fake::HEADSET.into(), false);
    let mut store = FakeRecord::default();
    let report = install(&mut fake, &mut store);
    assert_eq!(report.exit, Exit::Changed);
    let helper = read(&store).unwrap();
    let app = fxvad::Record::from_values(|n| store.values.get(n).cloned()).unwrap();
    assert_eq!(app.defaults_restore, helper.defaults_restore);
    assert_eq!(app.defaults_user, helper.defaults_user);
    assert_eq!(Some(app.defaults_before), helper.defaults_before);
    assert_eq!(app.keys.record_id, helper.record_id);
}

/// Only a row-11 run (a devnode this run creates) looks at the defaults.
#[test]
fn a_second_run_or_a_repair_never_touches_the_defaults() {
    let (mut fake, mut record) = installed();
    let report = install(&mut fake, &mut record);
    assert!(
        !fake.calls.iter().any(|c| c.starts_with("default")
            || c.starts_with("settle")
            || c.starts_with("!set-default")
            || c == "session-user"
            || c == "token-user"),
        "{:?}: {:#?}",
        report.exit,
        fake.calls
    );
    // A repair (row 8): the driver gone from CrossFX's device.
    let instance = crossfx_devnodes(&fake)[0].instance_id.clone();
    let devnode = fake.devnode_mut(&instance).unwrap();
    devnode.started = false;
    devnode.problem = Some(28);
    devnode.driver = None;
    fake.calls.clear();
    let report = install(&mut fake, &mut record);
    assert_eq!(report.exit, Exit::Changed, "{:#?}", report.lines);
    assert!(
        !fake
            .calls
            .iter()
            .any(|c| c.starts_with("settle") || c.starts_with("!set-default"))
    );
    // The first run's defaults stay in the record.
    assert_eq!(
        read(&record).unwrap().defaults_restore,
        Some(DefaultsRestore::Done)
    );
}

#[test]
fn a_user_accounts_sid_is_told_from_any_other() {
    for sid in [
        "S-1-5-21-1-2-3-1001",
        "s-1-5-21-3623811015-3361044348-30300820-1013",
        "S-1-12-1-1-2-3-4",
    ] {
        assert!(defaults::is_user_account_sid(sid), "{sid}");
    }
    for sid in [
        "S-1-5-18",
        "S-1-5-19",
        "S-1-5-20",
        "S-1-5-21",
        "S-1-5-21-",
        "S-1-5-32-544",
        "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464",
        "S-1-12-1",
        "S-1-1-0",
        "S-2-5-21-1-2-3",
        "S-1-5-21-1-x-3",
        "S-1-5-21-1-2-3 ",
        "",
        "Administrator",
    ] {
        assert!(!defaults::is_user_account_sid(sid), "{sid:?}");
    }
    assert!(defaults::is_sid("S-1-5-18"));
    assert!(!defaults::is_sid("S-1-5"));
}
