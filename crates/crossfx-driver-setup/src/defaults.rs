//! The default devices at the first installation (driver design rev 3 §3.2 item 9, §3.7, D28,
//! OD26): what E0 records and what E6 puts back.
//!
//! At the first installation of this driver Windows makes the new endpoint the default in **all
//! three roles** (#701's measurement; T-M1 records it on the owner's PC), and CrossFX's lane claims
//! console and multimedia only, so a communications default left there would route calls through
//! the lane while CrossFX runs and into a silent device after it stops. So a row-11 run (a devnode
//! this run creates; never an update or a repair):
//!
//! - **at E0** ([`at_e0`]) reads the default render endpoint of each role into its own view, and
//!   decides what the record says — `DefaultsBefore`, `DefaultsUser` and `DefaultsRestore =
//!   pending` (E0b's write-ahead value: a run cut off anywhere after it leaves the roles to the
//!   engine's start-time one-shot, wave 1's §4.5 rule 1);
//! - **after E5** ([`after_install`]) waits for the settle window (no default-change notification
//!   for 2 s, bounded at 15 s, and by the run's time limit), then puts back **every role whose
//!   default is now the new endpoint** to that role's device from its own E0 read when that device
//!   still exists and is active, through `IPolicyConfig` (`crossfx-policy`), and reads it back; a
//!   role whose old device is gone, inactive or was none is left as Windows set it and logged
//!   `role_kept_on_fxvad`; the `DefaultsRestore` E6 writes is `done` only when every moved role
//!   read back on its old device and nothing below forces `pending`;
//! - on exit 30 (the endpoint appears only after the restart) it restores nothing: `pending`.
//!
//! **Whose view the run has, and so what the record may say** (scope fix rounds 2–4):
//!
//! - **Inno** ([`Context::Inno`]): `DefaultsUser` is the signed-in user of the helper's own session
//!   (`WTSQuerySessionInformationW` + `LookupAccountNameW`), which under over-the-shoulder
//!   elevation is the signed-in user, not the elevating administrator. The helper compares its own
//!   token's user with it: **the same** (the owner's PC) — the rules above, `done` where every
//!   moved role read back on its old device; **different, or unreadable** — the helper's reads are
//!   another account's view and prove nothing for the user: it still makes its restore attempt
//!   from its own E0 read, but records `DefaultsBefore` as none for all three roles and always
//!   writes `pending`, so the one-shot puts every role still on the endpoint in the user's session
//!   on its fallback target and seeds nothing.
//! - **The `.msi`** ([`Context::Msi`], `install --msi-user <UserSID>`): Windows Installer's
//!   `UserSID`, passed in `CustomActionData`, is `DefaultsUser`; the helper runs as LocalSystem in
//!   session 0 (`Impersonate="no"`), so the token comparison is not its rule: it records its E0
//!   read as `DefaultsBefore` (C4 compares it with the user's own read) and, after its own restore
//!   attempt, **always writes `pending`**, whatever its read-back shows — the one-shot touches only
//!   roles still on the FxSound endpoint in the user's session. **C4's divergence switch**
//!   ([`MSI_SESSION0_IS_THE_USERS`]): should C4 show that session 0 reads other defaults than the
//!   signed-in user, the `.msi`'s helper moves no role and records `DefaultsBefore` as none, still
//!   `pending` (§3.2 item 9, the `[A → C4]` bullet).
//! - **No user account to name**: a SID that is not a user account's (`S-1-5-18`, `-19`, `-20`,
//!   any other not starting `S-1-5-21-` or, for Microsoft Entra, `S-1-12-1-`), an empty session
//!   user, a name `LookupAccountNameW` cannot resolve, or an `--msi-user` value that is not a SID:
//!   `DefaultsUser` none, `DefaultsBefore` none, `pending` after the helper's own restore attempt;
//!   the one-shot then runs in the console session's user's engine with the fallback target only.
//!
//! What the run found and did is in its log and in the record's `DefaultsMoved` and
//! `DefaultsRestored` (per role), which `plan --json`'s last-run block shows (T-M1).

use std::time::Duration;

use crossfx_core::fxvad::{DefaultsBefore, DefaultsRestore, Role};

use crate::os::{Os, SessionUser};

/// The settle window's quiet time: no default-change notification for this long (rev 2 §3.7).
pub const SETTLE_QUIET: Duration = Duration::from_secs(2);
/// The settle window's bound (rev 2 §3.7).
pub const SETTLE_BOUND: Duration = Duration::from_secs(15);
/// What the settle window leaves of the run's time limit, for E6's writes and the tag.
pub const SETTLE_MARGIN: Duration = Duration::from_secs(10);

/// C4's divergence switch (§3.2 item 9, the `[A → C4]` bullet; §7.4's
/// `msi_session0_matches_user`): `true` while session 0's default endpoints are taken to be the
/// signed-in user's. If C4 shows them differ, this becomes `false` before the gate passes, and the
/// `.msi`'s helper then moves no role and records `DefaultsBefore` as none (with `pending`); C4 is
/// repeated on that build.
pub const MSI_SESSION0_IS_THE_USERS: bool = true;

/// Which installer started the helper, for the defaults' rules (module docs).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Context {
    /// `setup.exe` (Inno): the helper runs elevated in the user's session.
    #[default]
    Inno,
    /// The `.msi`: the helper runs as LocalSystem in session 0; `user` is the `--msi-user` value
    /// (Windows Installer's `UserSID`), `None` when it was empty.
    Msi {
        /// The `UserSID` passed.
        user: Option<String>,
    },
}

/// Whether `text` has a SID's string form: `S-1-<authority>-<sub>…`, decimal parts, at least
/// one sub-authority, 15 sub-authorities at most.
#[must_use]
pub fn is_sid(text: &str) -> bool {
    let mut parts = text.split('-');
    if !parts.next().is_some_and(|s| s.eq_ignore_ascii_case("S")) || parts.next() != Some("1") {
        return false;
    }
    let rest: Vec<&str> = parts.collect();
    (2..=16).contains(&rest.len())
        && rest
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 20 && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `sid` names a user account: a local or domain account (`S-1-5-21-…`) or a Microsoft
/// Entra one (`S-1-12-1-…`). A well-known service SID (`S-1-5-18`, `-19`, `-20`) or any other is
/// not (§3.2 item 9, "No user account to name").
#[must_use]
pub fn is_user_account_sid(sid: &str) -> bool {
    if !is_sid(sid) {
        return false;
    }
    let upper = sid.to_ascii_uppercase();
    let parts = upper.split('-').count();
    (upper.starts_with("S-1-5-21-") && parts > 4) || (upper.starts_with("S-1-12-1-") && parts > 4)
}

/// A user account's SID as the record holds it (`S` upper-case, as `ConvertSidToStringSidW`
/// writes it and the engine's own read gives it); `None` for anything that is not one.
fn user_account(sid: &str) -> Option<String> {
    let sid = sid.trim();
    is_user_account_sid(sid).then(|| format!("S{}", &sid[1..]))
}

/// What E0 decided about the defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtE0 {
    /// `DefaultsBefore` as the record holds it.
    pub before: DefaultsBefore,
    /// `DefaultsUser`.
    pub user: Option<String>,
    /// `DefaultsRestore` as E0b writes it: always `pending` (the write-ahead value).
    pub restore: DefaultsRestore,
    /// The helper's own E0 read: the targets of its restore attempt.
    pub own_read: DefaultsBefore,
    /// Whether E6 writes `pending` whatever the restore did (another view than the user's).
    pub always_pending: bool,
    /// Whether E6 makes a restore attempt at all (`false` only on C4's divergence path).
    pub moves_roles: bool,
    /// The log lines.
    pub lines: Vec<String>,
}

/// E0: read the three roles and decide the record's defaults (module docs).
pub fn at_e0(os: &mut impl Os, context: &Context) -> AtE0 {
    at_e0_with(os, context, MSI_SESSION0_IS_THE_USERS)
}

/// [`at_e0`] with C4's divergence switch given.
pub fn at_e0_with(os: &mut impl Os, context: &Context, msi_session0_is_the_users: bool) -> AtE0 {
    let mut lines = Vec::new();
    let mut own_read = DefaultsBefore::default();
    for role in Role::ALL {
        match os.default_render(role) {
            Ok(id) => own_read.set(role, id),
            Err(error) => lines.push(format!(
                "E0: the {} default could not be read ({error}); taken as none",
                role.key()
            )),
        }
    }
    lines.push(format!(
        "E0: the defaults before: {}",
        own_read.to_lines().join(" ")
    ));
    let (user, msi) = match context {
        Context::Inno => {
            let user = match os.session_user() {
                SessionUser::Sid(sid) => named(&sid, "the session's user", &mut lines),
                SessionUser::Empty => {
                    lines.push("E0: nobody is signed in to this session".into());
                    None
                }
                SessionUser::Unresolved(name) => {
                    lines.push(format!(
                        "E0: the session's user {name:?} could not be resolved to a SID"
                    ));
                    None
                }
            };
            (user, false)
        }
        Context::Msi { user } => {
            let user = match user {
                Some(sid) => named(sid, "the .msi's UserSID", &mut lines),
                None => {
                    lines.push("E0: the .msi passed no UserSID".into());
                    None
                }
            };
            (user, true)
        }
    };
    let mut at = AtE0 {
        before: DefaultsBefore::default(),
        user: user.clone(),
        restore: DefaultsRestore::Pending,
        own_read: own_read.clone(),
        always_pending: true,
        moves_roles: true,
        lines,
    };
    match (&user, msi) {
        (None, _) => {
            at.lines.push(
                "E0: no user account to name: DefaultsUser and DefaultsBefore none, pending".into(),
            );
            if msi && !msi_session0_is_the_users {
                at.moves_roles = false;
            }
        }
        (Some(user), true) => {
            if msi_session0_is_the_users {
                at.before = own_read;
                at.lines.push(format!(
                    "E0: the .msi runs in session 0: DefaultsUser {user}, DefaultsBefore as read, \
                     always pending"
                ));
            } else {
                at.moves_roles = false;
                at.lines.push(format!(
                    "E0: the .msi runs in session 0, whose defaults are not the user's: \
                     DefaultsUser {user}, DefaultsBefore none, no role moved, pending"
                ));
            }
        }
        (Some(user), false) => match os.token_user() {
            Some(token) if token.trim().eq_ignore_ascii_case(user) => {
                at.before = own_read;
                at.always_pending = false;
                at.lines
                    .push(format!("E0: DefaultsUser {user}, the helper's own account"));
            }
            token => {
                at.lines.push(format!(
                    "E0: DefaultsUser {user}, but the helper runs as {}: its view is not the \
                     user's, DefaultsBefore none, pending",
                    token.as_deref().unwrap_or("an account it cannot read")
                ));
            }
        },
    }
    at
}

/// `sid` as `DefaultsUser`, or `None` (logged) when it is not a user account's.
fn named(sid: &str, whose: &str, lines: &mut Vec<String>) -> Option<String> {
    let user = user_account(sid);
    if user.is_none() {
        lines.push(format!(
            "E0: {whose} {:?} is not a user account's SID",
            sid.trim()
        ));
    }
    user
}

/// What E6 found and did about the defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AfterInstall {
    /// The `DefaultsRestore` E6 writes.
    pub restore: DefaultsRestore,
    /// `DefaultsMoved`: the roles found on the new endpoint after the settle window; `None` when
    /// the run did not look (exit 30, no endpoint, no restore attempt).
    pub moved: Option<Vec<Role>>,
    /// `DefaultsRestored`: of those, the roles put back and read back on their old device.
    pub restored: Option<Vec<Role>>,
    /// The log lines.
    pub lines: Vec<String>,
}

impl AfterInstall {
    fn pending(lines: Vec<String>) -> Self {
        Self {
            restore: DefaultsRestore::Pending,
            moved: None,
            restored: None,
            lines,
        }
    }
}

fn keys(roles: &[Role]) -> String {
    if roles.is_empty() {
        "none".into()
    } else {
        roles.iter().map(|r| r.key()).collect::<Vec<_>>().join(",")
    }
}

/// After E5: the settle window and the put-back (module docs). `instance` is the new devnode,
/// `reboot` whether E4 asked for a restart (exit 30), `remaining` the run's time left.
pub fn after_install(
    os: &mut impl Os,
    e0: &AtE0,
    instance: &str,
    reboot: bool,
    remaining: Duration,
) -> AfterInstall {
    if reboot {
        return AfterInstall::pending(vec![
            "E6: the endpoint appears after the restart: no default is put back now; CrossFX's \
             first start does it (DefaultsRestore pending)"
                .into(),
        ]);
    }
    if !e0.moves_roles {
        return AfterInstall::pending(vec![
            "E6: no default is put back from session 0; CrossFX's first start does it \
             (DefaultsRestore pending)"
                .into(),
        ]);
    }
    let Some(endpoint) = os.endpoint_of(instance) else {
        return AfterInstall::pending(vec![format!(
            "E6: {instance} has no render endpoint yet: no default is put back now; CrossFX's \
             first start does it (DefaultsRestore pending)"
        )]);
    };
    let mut lines = Vec::new();
    let bound = SETTLE_BOUND.min(remaining.saturating_sub(SETTLE_MARGIN));
    if bound < SETTLE_QUIET {
        lines.push(format!(
            "E6: {remaining:?} left of the time limit is too little for the settle window: no \
             default is put back now; CrossFX's first start does it (DefaultsRestore pending)"
        ));
        return AfterInstall::pending(lines);
    }
    if os.settle_defaults(SETTLE_QUIET, bound) {
        lines.push("E6: the defaults settled".into());
    } else {
        lines.push(format!(
            "E6: the defaults were still changing after {bound:?}; they are read now"
        ));
    }
    let mut moved = Vec::new();
    let mut restored = Vec::new();
    let mut pending = e0.always_pending;
    for role in Role::ALL {
        let now = match os.default_render(role) {
            Ok(now) => now,
            Err(error) => {
                pending = true;
                lines.push(format!(
                    "E6: the {} default could not be read ({error}); left to CrossFX's first start",
                    role.key()
                ));
                continue;
            }
        };
        if !now
            .as_deref()
            .is_some_and(|id| id.eq_ignore_ascii_case(&endpoint))
        {
            continue;
        }
        moved.push(role);
        let target = e0
            .own_read
            .get(role)
            .filter(|id| !id.eq_ignore_ascii_case(&endpoint))
            .map(str::to_owned);
        let Some(target) = target.filter(|id| os.endpoint_active(id)) else {
            pending = true;
            lines.push(format!(
                "E6: role_kept_on_fxvad {}: its device before the install is gone, inactive or \
                 was none; CrossFX's first start puts it on its fallback target",
                role.key()
            ));
            continue;
        };
        if let Err(error) = os.set_default_render(&target, role) {
            pending = true;
            lines.push(format!(
                "E6: the {} default could not be put back on {target} ({error}); left to \
                 CrossFX's first start",
                role.key()
            ));
            continue;
        }
        match os.default_render(role) {
            Ok(Some(back)) if back.eq_ignore_ascii_case(&target) => {
                restored.push(role);
                lines.push(format!(
                    "E6: the {} default is back on {target}",
                    role.key()
                ));
            }
            _ => {
                pending = true;
                lines.push(format!(
                    "E6: the {} default did not stay on {target}; left to CrossFX's first start",
                    role.key()
                ));
            }
        }
    }
    lines.push(format!("E6: defaults_moved={}", keys(&moved)));
    lines.push(format!("E6: defaults_restored={}", keys(&restored)));
    let restore = if pending {
        DefaultsRestore::Pending
    } else {
        DefaultsRestore::Done
    };
    lines.push(format!("E6: DefaultsRestore {}", restore.key()));
    AfterInstall {
        restore,
        moved: Some(moved),
        restored: Some(restored),
        lines,
    }
}
