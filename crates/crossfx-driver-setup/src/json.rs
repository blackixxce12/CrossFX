//! `plan --json` (driver design rev 2 §3.2.2, rev 3 §3.2 items 3, 6 and 9): the facts and the
//! decision, for the setup, the diagnostics and the owner's checks (T-M1 reads the last-run block).
//! No memory-integrity field (OD23, T-U4).

use crossfx_core::fxvad::{self, Ownership, RecordData};
use serde_json::{Value, json};

use crate::decide::{Action, Decision, Step};
use crate::facts::{DevnodeInfo, Facts, HELPER_ARCH, TagState};

/// The JSON document `plan --json` prints.
#[must_use]
pub fn plan(facts: &Facts, decision: &Decision, crossfx: &str) -> Value {
    let keys = facts.record_keys();
    let devnodes: Vec<Value> = facts
        .devnodes
        .iter()
        .map(|d| devnode(d, d.ownership(keys.as_ref())))
        .collect();
    let staged: Vec<Value> = facts
        .staged
        .iter()
        .map(|p| serde_json::to_value(p).unwrap_or(Value::Null))
        .collect();
    json!({
        "helper": { "crossfx": crossfx, "arch": HELPER_ARCH },
        "fxsound": {
            "product": serde_json::to_value(facts.fxsound.product).unwrap_or(Value::Null),
            "process": facts.fxsound.process,
            "installed": facts.fxsound.installed_for_install(),
        },
        "native": facts.native.key(),
        "platform": serde_json::to_value(&facts.platform).unwrap_or(Value::Null),
        "bundled": Facts::bundled().map(|b| b.to_inf()),
        "source": { "tag": fxvad::SOURCE_TAG, "commit": fxvad::SOURCE_COMMIT },
        "version_that_binds": facts.version_that_binds().map(|v| v.to_inf()),
        "devnodes": devnodes,
        "staged": staged,
        "record": facts.record.as_ref().map(record),
        "decision": self::decision(decision),
        "last_run": facts.record.as_ref().map(last_run),
    })
}

/// The lines plain `plan` (and `plan --summary`) adds for the setup program, after its lines for
/// people (driver design rev 2 §3.4.1): the setup's driver page names the version that will bind
/// and, when another program's FxSound driver is present, that device and its problem code. One
/// `setup.<key>=<value>` per line, so that the setup's code reads them without parsing anything
/// else (`packaging/windows/crossfx.iss`, `PlanValue`):
///
/// - `setup.binds=<version>, <date>`: the (date, version) a new devnode would bind, when known;
/// - `setup.other=<problem>|<version>, <date>|<instance id>`: each present fxvad devnode of another
///   program, its problem code and driver empty when it has none; the instance id comes last,
///   since nothing in it is excluded.
#[must_use]
pub fn setup_lines(facts: &Facts) -> Vec<String> {
    let ver = |v: Option<fxvad::DriverVer>| {
        v.map_or_else(String::new, |v| format!("{}, {}", v.version, v.date))
    };
    let keys = facts.record_keys();
    let mut lines = Vec::new();
    if let Some(binds) = facts.version_that_binds() {
        lines.push(format!("setup.binds={}", ver(Some(binds))));
    }
    for d in facts
        .present_fxvad()
        .filter(|d| d.ownership(keys.as_ref()) == Ownership::Other)
    {
        lines.push(format!(
            "setup.other={}|{}|{}",
            d.problem.map_or_else(String::new, |p| p.to_string()),
            ver(d.bound_ver()),
            d.instance_id
        ));
    }
    lines
}

/// The word `install`'s line `setup.action=<word>` gives the setup program's finish page for a
/// changing row (rows 11, 7, 8): `install`, `update` or `repair`; `None` for a row that changes
/// nothing. Printed before the transaction runs, so only its exit code says whether it succeeded
/// (`packaging/windows/crossfx.iss`, `DriverOutcome`). The uninstall's `remove` says
/// `setup.kept=<instance id>` where R1 keeps CrossFX's device because the original FxSound is
/// installed. `install --owned-only` that finds nothing of CrossFX's (row 11, exit 2) says
/// `setup.action=none` ([`SETUP_ACTION_NONE`]), so that the finish page does not call that exit 2
/// "up to date".
#[must_use]
pub const fn setup_action(action: &Action) -> Option<&'static str> {
    match action {
        Action::Install { .. } => Some("install"),
        Action::Update { .. } => Some("update"),
        Action::Repair { .. } => Some("repair"),
        Action::Nothing { .. } => None,
    }
}

/// The word of `setup.action=<word>` for `install --owned-only` that found nothing of CrossFX's
/// (row 11): exit 2, but nothing is installed (`packaging/windows/crossfx.iss`, `DriverOutcome`).
pub const SETUP_ACTION_NONE: &str = "none";

fn devnode(d: &DevnodeInfo, ownership: Ownership) -> Value {
    json!({
        "instance_id": d.instance_id,
        "kind": fxvad::kind_key(d.kind),
        "service": d.service,
        "hardware_id": d.hardware_ids.first(),
        "present": d.present,
        "started": d.started,
        "problem": d.problem,
        "driver": d.driver.as_ref().map(|b| serde_json::to_value(b).unwrap_or(Value::Null)),
        "install_date": d.install_date.map(fxvad::filetime_to_iso),
        "first_install_date": d.first_install_date.map(fxvad::filetime_to_iso),
        "tag": match &d.tag {
            TagState::Read(_) => "read",
            TagState::Absent => "absent",
            TagState::Unreadable => "unreadable",
        },
        "ownership": match ownership {
            Ownership::CrossFx => "crossfx",
            Ownership::Other => "other",
        },
        "endpoint_disabled": d.endpoint_disabled,
        "render_endpoint": d.render_endpoint,
    })
}

fn record(r: &RecordData) -> Value {
    json!({
        "record_version": r.version,
        "record_id": r.record_id,
        "state": r.state.as_ref().map(|s| s.key().to_owned()),
        "devnode_step": r.devnode_step.map(|s| s.key()),
        "device_instance_id": r.device_instance_id,
        "packages": r.packages.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "installed_version": r.installed_version,
        "installed_date": r.installed_date,
        "installed_by": r.installed_by,
        "installed_at": r.installed_at,
    })
}

/// The last first-installation run's defaults (D28, §3.2 item 9; T-M1 reads them): what E0
/// recorded, the roles E6 found on the new endpoint after the settle window (`defaults_moved`) and
/// those it put back (`defaults_restored`), per role, `null` where the run did not look (exit 30,
/// no endpoint yet, C4's divergence path), and the `DefaultsRestore` it wrote.
fn last_run(r: &RecordData) -> Value {
    let roles = |roles: &Option<Vec<fxvad::Role>>| {
        roles
            .as_ref()
            .map(|roles| roles.iter().map(|r| r.key()).collect::<Vec<_>>())
    };
    json!({
        "defaults_before": r.defaults_before.as_ref().map(fxvad::DefaultsBefore::to_lines),
        "defaults_user": r.defaults_user,
        "defaults_moved": roles(&r.defaults_moved),
        "defaults_restored": roles(&r.defaults_restored),
        "defaults_restore": r.defaults_restore.map(fxvad::DefaultsRestore::key),
    })
}

fn decision(d: &Decision) -> Value {
    let steps: Vec<&str> = d
        .steps
        .iter()
        .map(|s| match s {
            Step::Recover => "recover",
            Step::CommitRestart => "commit_after_restart",
            Step::Rebuild { .. } => "rebuild_record",
            Step::DeleteStale => "delete_stale_record",
        })
        .collect();
    let (action, instance, stage, reason) = match &d.action {
        Action::Nothing { reason, .. } => ("nothing", None, None, Some(reason.as_str())),
        Action::Update { instance } => ("update", Some(instance.as_str()), Some(true), None),
        Action::Repair { instance, stage } => {
            ("repair", Some(instance.as_str()), Some(*stage), None)
        }
        Action::Install { stage } => ("install", None, Some(*stage), None),
    };
    json!({
        "steps": steps,
        "row": d.action.row(),
        "action": action,
        "instance_id": instance,
        "stage": stage,
        "reason": reason,
        "exit": d.summary_exit().code(),
    })
}
