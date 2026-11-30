//! The decision tables as pure functions of the facts (driver design rev 2 §3.2.3 and §3.2.5,
//! rev 3 §3.2 item 1): `install`'s rows 1–11 ([`decide`], T-U4) and `remove`'s R1–R4
//! ([`decide_remove`], T-U5), with the FxSound check split of rev 3 (exit 9).
//!
//! The rows are evaluated in order and the first that matches decides. Rows 3, 4 and 10 change
//! only the record (finish or undo an interrupted run, rebuild the record from the tag, delete a
//! stale record) and then the table is evaluated again; [`decide`] simulates them, so that `plan`
//! reports the decision that follows them, and the engine runs them one at a time and reads the
//! facts again after each.

use crossfx_core::fxvad::{DevnodeStep, HARDWARE_ID, Ownership, RecordData, RecordState};

use crate::exit::Exit;
use crate::facts::{
    DevnodeInfo, Facts, HELPER_ARCH, PROBLEM_NEED_RESTART, RemoveFxsound, TagState,
};

/// A step that changes only the record, after which the table is evaluated again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Row 3: the record says `Installing` or `Updating`: finish or undo that run.
    Recover,
    /// Row 3's commit after a restart: the record says `RebootPending` and the devnode it names
    /// now works and carries the record's `RecordId` on its tag (ownership (a)): E6's commit is
    /// made now — `State = Installed`, the live device facts, the tag's pid 9 and pid 5 — so that
    /// R2b and a later tag-only adoption (row 4) compare with the devnode as it is after the
    /// restart, not as it was before it.
    CommitRestart,
    /// Row 4: CrossFX's tagged devnode without a record: rebuild the record from the tag.
    Rebuild {
        /// The devnode.
        instance: String,
    },
    /// Row 10: a record but no devnode CrossFX owns: delete the stale record.
    DeleteStale,
}

/// What `install` does in the end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Nothing changes: rows 1, 2, 5, 6, 9 (and `--owned-only` with nothing of CrossFX's).
    Nothing {
        /// The row that decided.
        row: u8,
        /// The exit code.
        exit: Exit,
        /// Why, for the log.
        reason: String,
    },
    /// Row 7: a targeted update of CrossFX's devnode to the bundle.
    Update {
        /// CrossFX's devnode.
        instance: String,
    },
    /// Row 8: a repair of CrossFX's devnode.
    Repair {
        /// CrossFX's devnode.
        instance: String,
        /// Whether E1 stages the bundle (no staged FxSound package at least as new).
        stage: bool,
    },
    /// Row 11: a full install, E0–E6.
    Install {
        /// Whether E1 stages the bundle (skipped when a staged FxSound package is at least as new).
        stage: bool,
    },
}

impl Action {
    /// The row that decided.
    #[must_use]
    pub const fn row(&self) -> u8 {
        match self {
            Self::Nothing { row, .. } => *row,
            Self::Update { .. } => 7,
            Self::Repair { .. } => 8,
            Self::Install { .. } => 11,
        }
    }
}

/// The steps before the action and the action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// Rows 3, 4 and 10, in the order they apply.
    pub steps: Vec<Step>,
    /// The final row.
    pub action: Action,
}

impl Decision {
    /// `plan --summary`'s exit code: 0 would install a new device, 8 would update or repair, else
    /// the code of the row that decides.
    #[must_use]
    pub const fn summary_exit(&self) -> Exit {
        match &self.action {
            Action::Nothing { exit, .. } => *exit,
            Action::Update { .. } | Action::Repair { .. } => Exit::WouldUpdate,
            Action::Install { .. } => Exit::Changed,
        }
    }

    /// Whether anything changes (a step or a changing action): the preconditions of E0 apply.
    #[must_use]
    pub const fn changes(&self) -> bool {
        !self.steps.is_empty() || !matches!(self.action, Action::Nothing { .. })
    }
}

fn nothing(row: u8, exit: Exit, reason: impl Into<String>) -> Action {
    Action::Nothing {
        row,
        exit,
        reason: reason.into(),
    }
}

/// The first row that matches `facts`, before any step: a step, or the final action.
pub fn first(facts: &Facts, owned_only: bool, done: &[Step]) -> Result<Step, Action> {
    // Row 1, before everything: not even an interrupted CrossFX install is touched while FxSound
    // is installed (D5).
    if facts.fxsound.installed_for_install() {
        return Err(nothing(
            1,
            Exit::FxsoundInstalled,
            "the original FxSound is installed (Windows Installer, or a process named FxSound.exe)",
        ));
    }
    // Row 2.
    if facts.native.key() != HELPER_ARCH {
        return Err(nothing(
            2,
            Exit::WrongArch,
            format!(
                "this machine is {}, the helper is {HELPER_ARCH}",
                facts.native.key()
            ),
        ));
    }
    // Row 3.
    if let Some(record) = &facts.record
        && matches!(
            record.state,
            Some(RecordState::Installing | RecordState::Updating)
        )
        && !done.contains(&Step::Recover)
    {
        return Ok(Step::Recover);
    }
    // Row 3, after a restart: commit an install that waited for one.
    if restart_commit_target(facts).is_some() && !done.contains(&Step::CommitRestart) {
        return Ok(Step::CommitRestart);
    }
    // Row 4: a devnode with CrossFX's tag and no record, which the ownership function calls
    // CrossFX's.
    if facts.record.is_none()
        && let Some(devnode) = facts
            .present_fxvad()
            .find(|d| d.ownership(None) == Ownership::CrossFx && d.tag_data().is_some())
    {
        let step = Step::Rebuild {
            instance: devnode.instance_id.clone(),
        };
        if !done.contains(&step) {
            return Ok(step);
        }
    }
    let keys = facts.record_keys();
    // Row 5: another program's present fxvad devnode, whether or not CrossFX's is beside it.
    let others: Vec<&DevnodeInfo> = facts
        .present_fxvad()
        .filter(|d| d.ownership(keys.as_ref()) == Ownership::Other)
        .collect();
    if !others.is_empty() {
        let working = others.iter().any(|d| d.working() && !d.endpoint_disabled);
        let names: Vec<&str> = others.iter().map(|d| d.instance_id.as_str()).collect();
        return Err(if working {
            nothing(
                5,
                Exit::OtherWorking,
                format!(
                    "an FxSound driver installed by another program works: {}",
                    names.join(", ")
                ),
            )
        } else {
            nothing(
                6,
                Exit::OtherNotWorking,
                format!(
                    "an FxSound driver installed by another program is present but not working: {}",
                    names.join(", ")
                ),
            )
        });
    }
    if let Some(owned) = facts.owned() {
        return Err(owned_row(facts, owned));
    }
    // Row 10.
    if facts.record.is_some() {
        if done.contains(&Step::DeleteStale) {
            return Err(nothing(
                10,
                Exit::Failed,
                "the stale record could not be deleted",
            ));
        }
        return Ok(Step::DeleteStale);
    }
    // Row 11 (`--owned-only` stops before it).
    if owned_only {
        return Err(nothing(
            11,
            Exit::Nothing,
            "--owned-only: nothing of CrossFX's is installed",
        ));
    }
    Err(Action::Install {
        stage: !facts.stage_skipped(),
    })
}

/// Rows 6–9 on CrossFX's own devnode, the only present fxvad one.
fn owned_row(facts: &Facts, owned: &DevnodeInfo) -> Action {
    let instance = owned.instance_id.clone();
    if owned.working() && !owned.endpoint_disabled {
        let bundle = Facts::bundled();
        return match (owned.bound_ver(), bundle) {
            (Some(bound), Some(bundle)) if bound >= bundle => nothing(
                6,
                Exit::Nothing,
                format!("CrossFX's FxSound driver {bound} is installed and up to date"),
            ),
            (Some(_), Some(_)) => Action::Update { instance },
            _ => nothing(
                6,
                Exit::Nothing,
                "CrossFX's FxSound driver works; its version could not be compared, so it is left \
                 as it is",
            ),
        };
    }
    // A device whose install waits for a restart (problem 14, or an exit-30 record whose device has
    // not started yet and shows no problem code) is not broken: row 8 would install again and ask
    // for the same restart. Exit 30 again, so that the outcome still says a restart is due.
    let reboot_pending = facts
        .record
        .as_ref()
        .is_some_and(|r| r.state == Some(RecordState::RebootPending));
    if owned.problem == Some(PROBLEM_NEED_RESTART)
        || (reboot_pending && owned.problem.is_none() && !owned.started)
    {
        return nothing(
            6,
            Exit::RestartNeeded,
            "CrossFX's FxSound driver finishes installing at the next restart; left as it is",
        );
    }
    match owned.problem {
        Some(code) if code != crate::facts::PROBLEM_DISABLED => {
            return Action::Repair {
                instance,
                stage: !facts.stage_skipped(),
            };
        }
        _ => {}
    }
    if owned.disabled() {
        return nothing(
            9,
            Exit::Disabled,
            "CrossFX's FxSound driver device is disabled; the setup leaves it so",
        );
    }
    nothing(
        6,
        Exit::Nothing,
        "CrossFX's FxSound driver device is present without a problem code but not started (a \
         restart may be pending); left as it is",
    )
}

/// The whole table on `facts`, the record-only steps simulated: what `plan` reports.
#[must_use]
pub fn decide(facts: &Facts, owned_only: bool) -> Decision {
    let mut facts = facts.clone();
    let mut steps = Vec::new();
    loop {
        match first(&facts, owned_only, &steps) {
            Err(action) => return Decision { steps, action },
            Ok(step) => {
                simulate(&mut facts, &step);
                steps.push(step);
            }
        }
    }
}

/// Whether the row-11 undo may remove the devnode `devnode` the record `record` names: CrossFX's
/// by the ownership function or, between E2 and E3, a devnode whose first hardware id is exactly
/// `ROOT\FXVAD` with no driver and no tag (rev 2 §3.2.4).
#[must_use]
pub fn undo_may_remove(record: &RecordData, devnode: &DevnodeInfo) -> bool {
    let recorded = record.device_instance_id.as_deref().unwrap_or("");
    if recorded.is_empty() || !recorded.eq_ignore_ascii_case(&devnode.instance_id) {
        return false;
    }
    if devnode.ownership(Some(&record.keys())) == Ownership::CrossFx {
        return true;
    }
    matches!(
        record.devnode_step,
        Some(DevnodeStep::Created | DevnodeStep::Registered)
    ) && devnode.hardware_ids.first().map(String::as_str) == Some(HARDWARE_ID)
        && devnode.driver.is_none()
        && devnode.tag == TagState::Absent
}

/// Whether a record's run is still in flight: `Installing` or `Updating` (row 3).
#[must_use]
pub fn in_flight(record: &RecordData) -> bool {
    matches!(
        record.state,
        Some(RecordState::Installing | RecordState::Updating)
    )
}

/// The devnode [`Step::CommitRestart`] commits: the record says `RebootPending`, and the devnode
/// it names is present, works and carries the record's `RecordId` on its tag (ownership (a)).
#[must_use]
pub fn restart_commit_target(facts: &Facts) -> Option<&DevnodeInfo> {
    let record = facts.record.as_ref()?;
    if record.state != Some(RecordState::RebootPending) {
        return None;
    }
    let instance = record.device_instance_id.as_deref()?;
    facts.present_fxvad().find(|d| {
        d.instance_id.eq_ignore_ascii_case(instance)
            && d.working()
            && matches!(d.tag, TagState::Read(_))
            && d.ownership(Some(&record.keys())) == Ownership::CrossFx
    })
}

/// E6's commit of `record` from the live `devnode`: `State = Installed`, the bound driver's
/// version and date, and the device facts R2b and ownership compare with. A fact the devnode
/// lacks is cleared, never kept from an earlier read.
#[must_use]
pub fn committed(record: &RecordData, devnode: &DevnodeInfo) -> RecordData {
    let mut record = record.clone();
    commit_facts(&mut record, devnode);
    record.state = Some(RecordState::Installed);
    record
}

/// The live facts of `devnode` into `record` (E6), its state left as it is.
pub fn commit_facts(record: &mut RecordData, devnode: &DevnodeInfo) {
    if let Some(ver) = devnode.bound_ver() {
        record.installed_version = Some(ver.version.to_string());
        record.installed_date = Some(ver.date.to_string());
    }
    record.device_install_date = devnode.install_date;
    record.device_driver_inf_path = devnode.driver.as_ref().map(|d| d.inf_path.clone());
    record.device_first_install_date = devnode.first_install_date;
}

/// The facts after `step`, as if it succeeded.
fn simulate(facts: &mut Facts, step: &Step) {
    match step {
        Step::CommitRestart => {
            let Some(devnode) = restart_commit_target(facts).cloned() else {
                return;
            };
            if let Some(record) = &mut facts.record {
                *record = committed(record, &devnode);
            }
            if let Some(live) = facts
                .devnodes
                .iter_mut()
                .find(|d| d.instance_id.eq_ignore_ascii_case(&devnode.instance_id))
                && let TagState::Read(tag) = &mut live.tag
            {
                tag.first_install_date = devnode.first_install_date;
            }
        }
        Step::Recover => {
            let Some(record) = facts.record.clone() else {
                return;
            };
            match record.state {
                Some(RecordState::Installing) => {
                    facts.devnodes.retain(|d| !undo_may_remove(&record, d));
                    let added: Vec<&str> = record
                        .packages
                        .iter()
                        .filter(|p| p.added)
                        .map(|p| p.published_name.as_str())
                        .collect();
                    facts
                        .staged
                        .retain(|p| !added.contains(&p.published_name.as_str()));
                    facts.record = None;
                }
                _ => {
                    if let Some(record) = &mut facts.record {
                        record.state = Some(RecordState::Installed);
                    }
                }
            }
        }
        Step::Rebuild { instance } => {
            let devnode = facts
                .devnodes
                .iter()
                .find(|d| d.instance_id.eq_ignore_ascii_case(instance));
            facts.record = devnode.and_then(|d| {
                d.tag_data()?.rebuild_record(
                    &d.instance_id,
                    d.install_date,
                    d.driver.as_ref().map(|b| b.inf_path.as_str()),
                )
            });
        }
        Step::DeleteStale => facts.record = None,
    }
}

// ---- remove -------------------------------------------------------------------------------------

/// What `remove` (and `remove --dry-run`) does (rev 2 §3.2.5, rev 3 §3.2 item 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemovePlan {
    /// R1: FxSound's product is registered (or the query failed): change nothing on the system;
    /// `remove` deletes the record, the tagged devnode stays. Exit 3.
    FxsoundInstalled {
        /// CrossFX's devnode, named for the uninstaller's message.
        owned: Option<String>,
        /// The record stays too: it says `Installing`, `Updating` or `RebootPending`, so it is
        /// the only evidence of a devnode its tag may not identify yet (an untagged devnode of
        /// an interrupted install, or a tag without pid 9 before the restart's commit).
        keep_record: bool,
    },
    /// Only a program named `FxSound.exe` runs: nothing at all changes. Exit 9.
    FxsoundRunning,
    /// R1b: the wrong architecture. Exit 11.
    WrongArch,
    /// R2: no record and no devnode with CrossFX's tag. Exit 2.
    NothingOfCrossfx,
    /// R2a–R4: remove CrossFX's devnode (if one is owned), its verified packages and the record.
    Remove {
        /// Row 3 first: the record says `Installing` or `Updating`, and that run is finished or
        /// undone (as `install` would) before R2 is evaluated again — an interrupted install's
        /// untagged devnode is identified only by the record and its `DevnodeStep`.
        recover: bool,
        /// Row 3's commit after a restart first ([`Step::CommitRestart`]).
        commit: bool,
        /// The record is rebuilt from the tag first (row 4).
        rebuild: Option<String>,
        /// CrossFX's devnode, when the ownership function finds one.
        owned: Option<String>,
        /// R2b: another installer has installed a driver on it since E6.
        shared: bool,
    },
}

impl RemovePlan {
    /// `remove --dry-run`'s exit code: what `remove` would do.
    #[must_use]
    pub const fn dry_run_exit(&self) -> Exit {
        match self {
            Self::FxsoundInstalled { .. } => Exit::FxsoundInstalled,
            Self::FxsoundRunning => Exit::FxsoundRunning,
            Self::WrongArch => Exit::WrongArch,
            Self::NothingOfCrossfx => Exit::Nothing,
            Self::Remove { shared: true, .. } => Exit::SharedDevice,
            Self::Remove { .. } => Exit::Changed,
        }
    }

    /// Whether `remove` (not `--dry-run`) changes anything on this plan: the record (R1, unless it
    /// stays) or the system (R2a–R4). Such a run takes the single-run lock first and decides
    /// again on the facts read under it.
    #[must_use]
    pub const fn changes(&self, has_record: bool) -> bool {
        match self {
            Self::FxsoundInstalled { keep_record, .. } => has_record && !*keep_record,
            Self::Remove { .. } => true,
            Self::FxsoundRunning | Self::WrongArch | Self::NothingOfCrossfx => false,
        }
    }
}

/// Whether R1 keeps the record: it says a run is in flight, or an install waits for its restart.
#[must_use]
pub fn record_kept_at_r1(record: &RecordData) -> bool {
    in_flight(record) || record.state == Some(RecordState::RebootPending)
}

/// The remove table on `facts`.
#[must_use]
pub fn decide_remove(facts: &Facts) -> RemovePlan {
    // R1 first, before every other refusal and without the package files.
    match facts.fxsound.for_remove() {
        RemoveFxsound::Installed => {
            return RemovePlan::FxsoundInstalled {
                owned: owned_any(facts).map(|d| d.instance_id.clone()),
                keep_record: facts.record.as_ref().is_some_and(record_kept_at_r1),
            };
        }
        RemoveFxsound::ProcessOnly => return RemovePlan::FxsoundRunning,
        RemoveFxsound::Absent => {}
    }
    if facts.native.key() != HELPER_ARCH {
        return RemovePlan::WrongArch;
    }
    let mut facts = facts.clone();
    // Row 3 before R2: an interrupted run is finished or undone first, as `install` would.
    let recover = facts.record.as_ref().is_some_and(in_flight);
    if recover {
        simulate(&mut facts, &Step::Recover);
    }
    let commit = restart_commit_target(&facts).is_some();
    if commit {
        simulate(&mut facts, &Step::CommitRestart);
    }
    let mut rebuild = None;
    if facts.record.is_none() {
        let found = facts
            .present_fxvad()
            .find(|d| d.ownership(None) == Ownership::CrossFx && d.tag_data().is_some())
            .map(|d| d.instance_id.clone());
        if let Some(instance) = found {
            simulate(
                &mut facts,
                &Step::Rebuild {
                    instance: instance.clone(),
                },
            );
            rebuild = Some(instance);
        }
    }
    let Some(record) = facts.record.clone() else {
        return if recover {
            RemovePlan::Remove {
                recover,
                commit,
                rebuild: None,
                owned: None,
                shared: false,
            }
        } else {
            RemovePlan::NothingOfCrossfx
        };
    };
    let owned = facts.owned().cloned();
    let shared = owned.as_ref().is_some_and(|d| shared_signal(&record, d));
    RemovePlan::Remove {
        recover,
        commit,
        rebuild,
        owned: owned.map(|d| d.instance_id),
        shared,
    }
}

/// CrossFX's devnode by the record or, without one, by the tag.
fn owned_any(facts: &Facts) -> Option<&DevnodeInfo> {
    facts.owned().or_else(|| {
        facts
            .present_fxvad()
            .find(|d| d.ownership(None) == Ownership::CrossFx)
    })
}

/// R2b: the devnode's live `InstallDate` or `DriverInfPath` differs from what E6 recorded — another
/// installer has installed a driver on it since. A value the record lacks is not compared.
#[must_use]
pub fn shared_signal(record: &RecordData, devnode: &DevnodeInfo) -> bool {
    let date_differs = record
        .device_install_date
        .is_some_and(|recorded| devnode.install_date != Some(recorded));
    let inf_differs = record
        .device_driver_inf_path
        .as_deref()
        .is_some_and(|recorded| {
            devnode
                .driver
                .as_ref()
                .is_none_or(|d| !d.inf_path.eq_ignore_ascii_case(recorded))
        });
    date_differs || inf_differs
}
