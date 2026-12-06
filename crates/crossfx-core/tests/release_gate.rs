//! The driver's release gate (driver design rev 3 §7.4, §2.8; T-U1's rule, T-R8's record half):
//! `packaging/windows/fxvad/release-gate.toml` and the rule `support/release_gate.rs` holds.
//!
//! Three parts:
//! - the rule on fixtures: §7.4's template filled in as the owner's PC would pass it, then edited
//!   one field at a time — every edit the rule must refuse is refused, with a message naming why;
//! - the committed record: its form at every commit (the pins are the manifest's, every row of
//!   §7.4 is there once, the owner's decisions are recorded as §7.4 writes them, nothing claims a
//!   check that has not run);
//! - the release entry, which does nothing unless `CROSSFX_RELEASE_GATE` is set. `release.yml`
//!   sets it (package W4) and runs
//!   `cargo test -p crossfx-core --test release_gate -- --exact the_release_gate_admits_this_release`:
//!   `CROSSFX_RELEASE_GATE=windows` for a release with a Windows asset (T-M8a passed or the
//!   owner's record of 2026-12-01, `bundle = false` included), `=no-windows` for one without.
//!
//! Pure: it reads files of the tree and nothing of the machine, on every system.

#[path = "support/release_gate.rs"]
mod release_gate;

use release_gate::{
    CUT_DECISION_DATE, Check, GATE_ROWS, PERFORMED_ROWS, PLANNED_ROWS, Pins, RELEASE_ROW, Record,
    form_refusals, from_table, gate_refusals, release_refusals, repository_manifest,
    repository_record, t_m8a_refusals,
};
use toml::{Table, Value};

fn pins() -> Pins {
    repository_manifest().pins
}

/// §7.4's template, filled in as the owner's PC would pass it.
fn passed_gate(p: &Pins) -> Table {
    let text = format!(
        r#"
schema = 1
package_commit = "{}"
sys_git_blob   = "{}"
source_commit  = "{}"

[[check]]
id = "T-M1"
installer = ["setup", "msi"]
result = "passed"
date = "2026-12-08"
machine = "owner's PC: Windows 11 Home x64, build 26300"
crossfx_build = "CI run 51234567890, 1.1.0-rc.1"
apo_step = false
memory_integrity = "off"
secure_boot = "off"
leftover_fxsound_package = false
defaults_moved_setup = ["console", "multimedia", "communications"]
defaults_restored_setup = true
defaults_moved_msi_interactive = ["console", "multimedia", "communications"]
defaults_moved_msi_addlocal = ["console", "multimedia", "communications"]
defaults_restored_msi = true
msi_session0_matches_user = true
msi_session0_diverged_in = []
notes = "C1 and C4 as planned."

[[check]]
id = "T-M2"
result = "not_performed"
decided_by = "owner"
decision_date = "2026-11-29"
reason = "fxsound-app#701; the owner decided not to check Secure Boot on this PC."

[[check]]
id = "T-M3"
result = "not_performed"
decided_by = "owner"
decision_date = "2026-11-29"
reason = "fxsound-driver#10; the owner decided not to check it on this PC."

[[check]]
id = "T-M4"
installer = ["setup", "msi"]
result = "passed"
date = "2026-12-08"
machine = "owner's PC: Windows 11 Home x64, build 26300"
crossfx_build = "CI run 51234567890, 1.1.0-rc.1"

[[check]]
id = "T-M5"
result = "passed"
date = "2026-12-08"
machine = "owner's PC: Windows 11 Home x64, build 26300"
crossfx_build = "CI run 51234567890, 1.1.0-rc.1"

[[check]]
id = "T-M6"
installer = ["msi", "setup"]
result = "passed"
date = "2026-12-08"
machine = "owner's PC: Windows 11 Home x64, build 26300"
crossfx_build = "CI run 51234567890, 1.1.0-rc.1"

[[check]]
id = "T-M7"
gate = false
result = "failed"
notes = "a bug, fixed and checked again before the RC"

[[check]]
id = "T-M8a"
gate = false
release_required = true
result = "passed"
date = "2026-12-08"
crossfx_build = "CI run 51234567890, 1.1.0-rc.1-crashtest"
restored_build = "CI run 51234567890, 1.1.0-rc.1"
effective_mode = "fxsound-crossfx"
exit_code = "0xC0000409"
restarted_with = "--hide --after-crash"
restarts = 1
n11_shown = true
last_panic_file = true

[[check]]
id = "T-M11"
gate = false
result = "not_performed"
decided_by = "owner"
decision_date = "2026-12-08"
reason = "needs a second account the owner did not create"

[[check]]
id = "T-M14"
result = "not_performed"
decided_by = "owner"
decision_date = "2026-11-17"
reason = "No Windows 10 PC; the owner decided that the driver ships on Windows 10 without a manual check."
"#,
        p.package_commit, p.sys_git_blob, p.source_commit
    );
    toml::from_str(&text).expect("the fixture gate is TOML")
}

fn check_mut<'a>(gate: &'a mut Table, id: &str) -> &'a mut Table {
    gate.get_mut("check")
        .and_then(Value::as_array_mut)
        .unwrap()
        .iter_mut()
        .map(|v| v.as_table_mut().unwrap())
        .find(|c| c.get("id").and_then(Value::as_str) == Some(id))
        .unwrap_or_else(|| panic!("no {id} in the fixture"))
}

/// Row `id` back to pending: its result's fields go too (a pending row carries none).
fn make_pending(gate: &mut Table, id: &str) {
    let row = check_mut(gate, id);
    row.retain(|key, _| ["id", "gate", "release_required", "notes"].contains(&key));
    row.insert("result".into(), "pending".into());
}

fn remove_row(gate: &mut Table, id: &str) {
    gate.get_mut("check")
        .and_then(Value::as_array_mut)
        .unwrap()
        .retain(|c| c.get("id").and_then(Value::as_str) != Some(id));
}

/// What `rule` refuses in `table`; a record that does not parse is one refusal, its error.
fn refusals(table: &Table, rule: impl Fn(&Record) -> Vec<String>) -> Vec<String> {
    match from_table(table) {
        Ok(record) => rule(&record),
        Err(e) => vec![e],
    }
}

fn gate(table: &Table) -> Vec<String> {
    let p = pins();
    refusals(table, |r| gate_refusals(r, &p))
}

fn assert_refused(found: &[String], needle: &str) {
    assert!(
        found.iter().any(|r| r.contains(needle)),
        "expected a refusal naming '{needle}', got {found:#?}"
    );
}

fn gate_refused_with(edit: impl FnOnce(&mut Table), needle: &str) {
    let mut table = passed_gate(&pins());
    edit(&mut table);
    assert_refused(&gate(&table), needle);
}

fn t_m8a_refused_with(edit: impl FnOnce(&mut Table), needle: &str) {
    let mut table = passed_gate(&pins());
    edit(&mut table);
    assert_refused(&refusals(&table, t_m8a_refusals), needle);
}

// ---- §7.4's rule for bundle = true (T-U1) ----

#[test]
fn the_gate_rule_accepts_the_owners_passed_record() {
    let table = passed_gate(&pins());
    let found = gate(&table);
    assert!(found.is_empty(), "{found:#?}");
    assert!(refusals(&table, t_m8a_refusals).is_empty());
    // T-M14 passed (a Windows 10 PC after all) is as good as the owner's record.
    let mut table = passed_gate(&pins());
    let c = check_mut(&mut table, "T-M14");
    c.insert("result".into(), "passed".into());
    for key in ["decided_by", "decision_date", "reason"] {
        c.remove(key);
    }
    c.insert("date".into(), "2026-12-08".into());
    c.insert("machine".into(), "a Windows 10 22H2 x64 PC".into());
    c.insert(
        "crossfx_build".into(),
        "CI run 51234567890, 1.1.0-rc.1".into(),
    );
    let found = gate(&table);
    assert!(found.is_empty(), "{found:#?}");
    // The owner's T-M14 record without its date stands (§7.4 names only decided_by and reason).
    let mut table = passed_gate(&pins());
    check_mut(&mut table, "T-M14").remove("decision_date");
    let found = gate(&table);
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn the_gate_rule_refuses_other_pins() {
    gate_refused_with(
        |g| {
            g.insert("sys_git_blob".into(), "0".repeat(40).into());
        },
        "sys_git_blob",
    );
    gate_refused_with(
        |g| {
            g.insert("package_commit".into(), "1".repeat(40).into());
        },
        "package_commit",
    );
    gate_refused_with(
        |g| {
            g.remove("source_commit");
        },
        "source_commit",
    );
    gate_refused_with(
        |g| {
            g.insert("schema".into(), 2.into());
        },
        "schema",
    );
}

#[test]
fn the_gate_rule_needs_t_m1_and_t_m4_to_t_m6_passed_and_both_installers() {
    for id in ["T-M1", "T-M4", "T-M5", "T-M6"] {
        for result in ["failed", "pending"] {
            gate_refused_with(
                |g| {
                    check_mut(g, id).insert("result".into(), result.into());
                },
                &format!("{id} is not passed"),
            );
        }
        gate_refused_with(|g| remove_row(g, id), &format!("{id} missing"));
    }
    for id in ["T-M1", "T-M6"] {
        gate_refused_with(
            |g| {
                check_mut(g, id).insert("installer".into(), Value::Array(vec!["setup".into()]));
            },
            &format!("{id} is not passed for both installers"),
        );
        gate_refused_with(
            |g| {
                check_mut(g, id).remove("installer");
            },
            &format!("{id} is not passed for both installers"),
        );
    }
    gate_refused_with(
        |g| {
            check_mut(g, "T-M6").insert(
                "installer".into(),
                Value::Array(vec!["setup".into(), "zip".into()]),
            );
        },
        "installer names 'zip'",
    );
    // No other gate row not performed: only T-M2, T-M3 and T-M14 may be (D21).
    gate_refused_with(
        |g| {
            let c = check_mut(g, "T-M4");
            c.insert("result".into(), "not_performed".into());
            c.insert("decided_by".into(), "owner".into());
            c.insert("decision_date".into(), "2026-12-08".into());
            c.insert("reason".into(), "no time".into());
        },
        "T-M4 is not_performed",
    );
    // Nor T-M1 or T-M6, the short driver check's other two rows (AGENTS.md §2.10, 2026-12-01),
    // even as an owner's record of that very date.
    for id in ["T-M1", "T-M6"] {
        gate_refused_with(
            |g| {
                let c = check_mut(g, id);
                c.retain(|k, _| k == "id");
                c.insert("result".into(), "not_performed".into());
                c.insert("decided_by".into(), "owner".into());
                c.insert("decision_date".into(), CUT_DECISION_DATE.into());
                c.insert("reason".into(), "cut".into());
            },
            &format!("{id} is not_performed"),
        );
    }
}

/// The owner's record of 2026-12-01 for a row: not_performed, decided_by, date and a reason.
fn owner_cut_record(gate: &mut Table, id: &str, date: &str) {
    let c = check_mut(gate, id);
    c.retain(|k, _| ["id", "gate", "release_required"].contains(&k));
    c.insert("result".into(), "not_performed".into());
    c.insert("decided_by".into(), "owner".into());
    c.insert("decision_date".into(), date.into());
    c.insert(
        "reason".into(),
        "The owner cut 1.1.0's manual checks to one short driver check.".into(),
    );
}

#[test]
fn the_gate_rule_takes_t_m5_passed_or_as_the_owners_record_of_2026_12_01() {
    // AGENTS.md §2.10: T-M5 is not performed in 1.1.0.
    let mut table = passed_gate(&pins());
    owner_cut_record(&mut table, "T-M5", CUT_DECISION_DATE);
    let found = gate(&table);
    assert!(found.is_empty(), "{found:#?}");
    // Another date, another decider or no reason is no such record.
    gate_refused_with(
        |g| owner_cut_record(g, "T-M5", "2026-12-08"),
        "T-M5 is not the owner's not_performed record of 2026-12-01",
    );
    gate_refused_with(
        |g| {
            owner_cut_record(g, "T-M5", CUT_DECISION_DATE);
            check_mut(g, "T-M5").insert("decided_by".into(), "agent".into());
        },
        "T-M5 is not the owner's not_performed record of 2026-12-01",
    );
    gate_refused_with(
        |g| {
            owner_cut_record(g, "T-M5", CUT_DECISION_DATE);
            check_mut(g, "T-M5").insert("reason".into(), " ".into());
        },
        "T-M5 is not the owner's not_performed record of 2026-12-01",
    );
    // The planned rows may be the owner's records of that date (gate = false: not looked at).
    let mut table = passed_gate(&pins());
    for id in PLANNED_ROWS {
        if id != "T-M7" && id != "T-M11" {
            let checks = table
                .get_mut("check")
                .and_then(Value::as_array_mut)
                .unwrap();
            let mut row = Table::new();
            row.insert("id".into(), id.into());
            row.insert("gate".into(), false.into());
            row.insert("result".into(), "pending".into());
            checks.push(Value::Table(row));
        }
        owner_cut_record(&mut table, id, CUT_DECISION_DATE);
    }
    let found = gate(&table);
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn bundle_true_is_refused_while_the_short_checks_rows_are_pending_or_failed() {
    // The record as the sitting finds it: every decision of 2026-12-01 recorded, T-M1, T-M4 and
    // T-M6 still pending.
    let mut table = passed_gate(&pins());
    owner_cut_record(&mut table, "T-M5", CUT_DECISION_DATE);
    owner_cut_record(&mut table, RELEASE_ROW, CUT_DECISION_DATE);
    for id in PERFORMED_ROWS {
        make_pending(&mut table, id);
    }
    let found = gate(&table);
    for id in PERFORMED_ROWS {
        assert_refused(&found, &format!("{id} is not passed (pending)"));
    }
    // Each of the three alone keeps bundle = true out, pending or failed.
    for id in PERFORMED_ROWS {
        for result in ["pending", "failed"] {
            let mut table = passed_gate(&pins());
            owner_cut_record(&mut table, "T-M5", CUT_DECISION_DATE);
            if result == "pending" {
                make_pending(&mut table, id);
            } else {
                check_mut(&mut table, id).insert("result".into(), "failed".into());
            }
            let found = gate(&table);
            assert_refused(&found, &format!("{id} is not passed ({result})"));
        }
    }
}

#[test]
fn the_gate_rule_needs_t_m1s_defaults_fields_per_installer() {
    for key in [
        "defaults_restored_setup",
        "defaults_restored_msi",
        "msi_session0_matches_user",
    ] {
        gate_refused_with(
            |g| {
                check_mut(g, "T-M1").insert(key.into(), false.into());
            },
            key,
        );
        gate_refused_with(
            |g| {
                check_mut(g, "T-M1").remove(key);
            },
            key,
        );
    }
    for key in [
        "defaults_moved_msi_interactive",
        "defaults_moved_msi_addlocal",
    ] {
        gate_refused_with(
            |g| {
                check_mut(g, "T-M1").remove(key);
            },
            key,
        );
        gate_refused_with(
            |g| {
                check_mut(g, "T-M1").insert(
                    key.into(),
                    Value::Array(vec!["console".into(), "speakers".into()]),
                );
            },
            "names 'speakers'",
        );
    }
    // One diverging .msi install makes both booleans false and the record refused (V3-3).
    gate_refused_with(
        |g| {
            let c = check_mut(g, "T-M1");
            c.insert(
                "msi_session0_diverged_in".into(),
                Value::Array(vec!["addlocal".into()]),
            );
            c.insert("msi_session0_matches_user".into(), false.into());
        },
        "msi_session0_diverged_in is not an empty list",
    );
    // The two fields must agree with each other.
    gate_refused_with(
        |g| {
            check_mut(g, "T-M1").insert(
                "msi_session0_diverged_in".into(),
                Value::Array(vec!["interactive".into()]),
            );
        },
        "disagrees",
    );
    gate_refused_with(
        |g| {
            check_mut(g, "T-M1").insert(
                "msi_session0_diverged_in".into(),
                Value::Array(vec!["silent".into()]),
            );
        },
        "names 'silent'",
    );
    // An empty list is an observation (no role moved), not a missing one.
    let mut table = passed_gate(&pins());
    check_mut(&mut table, "T-M1")
        .insert("defaults_moved_msi_addlocal".into(), Value::Array(vec![]));
    assert!(gate(&table).is_empty(), "{:#?}", gate(&table));
    // The D28 fields belong to T-M1 alone.
    gate_refused_with(
        |g| {
            check_mut(g, "T-M4").insert("defaults_restored_setup".into(), true.into());
        },
        "T-M4: defaults_restored_setup is not a key of this row",
    );
}

#[test]
fn the_gate_rule_takes_t_m2_and_t_m3_only_as_the_owners_records() {
    for id in ["T-M2", "T-M3"] {
        for (key, value) in [
            ("result", Value::from("passed")),
            ("result", Value::from("failed")),
            ("result", Value::from("pending")),
            ("decided_by", Value::from("agent")),
            ("decision_date", Value::from("2026-11-30")),
            ("reason", Value::from("  ")),
        ] {
            gate_refused_with(
                |g| {
                    check_mut(g, id).insert(key.into(), value);
                },
                &format!("{id} is not the owner's not_performed record"),
            );
        }
        for key in ["decided_by", "decision_date", "reason"] {
            gate_refused_with(
                |g| {
                    check_mut(g, id).remove(key);
                },
                &format!("{id} is not the owner's not_performed record"),
            );
        }
        gate_refused_with(|g| remove_row(g, id), &format!("{id} missing"));
    }
    // ДР-2 (а)'s fallback form for T-M2 is withdrawn with the switch (OD24, §15).
    for key in ["finding_step", "finding"] {
        gate_refused_with(
            |g| {
                check_mut(g, "T-M2").insert(key.into(), "A0".into());
            },
            key,
        );
    }
}

#[test]
fn the_gate_rule_takes_t_m14_passed_or_as_the_owners_record() {
    for (key, value) in [
        ("result", Value::from("failed")),
        ("result", Value::from("pending")),
        ("decided_by", Value::from("agent")),
        ("decision_date", Value::from("2026-11-29")),
    ] {
        gate_refused_with(
            |g| {
                check_mut(g, "T-M14").insert(key.into(), value);
            },
            "T-M14",
        );
    }
    gate_refused_with(
        |g| {
            check_mut(g, "T-M14").remove("reason");
        },
        "T-M14",
    );
    gate_refused_with(|g| remove_row(g, "T-M14"), "T-M14 missing");
    // A passed T-M14 carries no decision.
    gate_refused_with(
        |g| {
            check_mut(g, "T-M14").insert("result".into(), "passed".into());
        },
        "T-M14: decided_by belongs to a not_performed row",
    );
}

#[test]
fn the_gate_rule_ignores_the_planned_rows_and_refuses_unknown_rows() {
    // T-M7 failed and T-M11 not performed: the record still passes (gate = false), and so does
    // a pending T-M8a, which is T-R8's alone.
    let mut table = passed_gate(&pins());
    make_pending(&mut table, RELEASE_ROW);
    let found = gate(&table);
    assert!(found.is_empty(), "{found:#?}");
    gate_refused_with(
        |g| {
            check_mut(g, "T-M7").remove("gate");
        },
        "T-M7 is no gate row",
    );
    gate_refused_with(
        |g| {
            check_mut(g, "T-M7").insert("gate".into(), true.into());
        },
        "T-M7: gate = true",
    );
    gate_refused_with(
        |g| {
            check_mut(g, "T-M1").insert("gate".into(), false.into());
        },
        "T-M1 is a gate row",
    );
    gate_refused_with(
        |g| {
            let checks = g.get_mut("check").and_then(Value::as_array_mut).unwrap();
            let copy = checks[0].clone();
            checks.push(copy);
        },
        "T-M1 twice",
    );
    for id in ["T-M3a", "T-M13", "T-M15"] {
        gate_refused_with(
            |g| {
                let checks = g.get_mut("check").and_then(Value::as_array_mut).unwrap();
                let mut row = Table::new();
                row.insert("id".into(), id.into());
                row.insert("gate".into(), false.into());
                row.insert("result".into(), "passed".into());
                checks.push(Value::Table(row));
            },
            &format!("{id} is no row of §7.4"),
        );
    }
    gate_refused_with(
        |g| {
            check_mut(g, "T-M7").insert("release_required".into(), true.into());
        },
        "release_required is T-M8a's alone",
    );
    // A planned row the owner declines carries the owner's decision (§7.4).
    gate_refused_with(
        |g| {
            check_mut(g, "T-M11").remove("reason");
        },
        "T-M11: not_performed without a reason",
    );
}

#[test]
fn a_pending_row_carries_no_results_fields() {
    // pa4: W9 half-filling T-M1 and leaving it pending is refused, whatever the field.
    for (key, value) in [
        (
            "installer",
            Value::Array(vec!["setup".into(), "msi".into()]),
        ),
        ("crossfx_build", Value::from("CI run 1, 1.1.0-rc.1")),
        ("machine", Value::from("owner's PC")),
        ("defaults_moved_setup", Value::Array(vec!["console".into()])),
    ] {
        gate_refused_with(
            |g| {
                let row = check_mut(g, "T-M1");
                row.insert("result".into(), "pending".into());
                for drop in ["date", "defaults_restored_setup", "defaults_restored_msi"] {
                    row.remove(drop);
                }
                row.insert(key.into(), value);
            },
            &format!("T-M1: {key} is a result's field; a pending row carries none"),
        );
    }
    // T-M8a's fields on a pending T-M8a too.
    let mut table = passed_gate(&pins());
    check_mut(&mut table, "T-M8a").insert("result".into(), "pending".into());
    let found = gate(&table);
    assert_refused(&found, "T-M8a: date is a result's field");
    assert_refused(&found, "T-M8a: restored_build is a result's field");
}

#[test]
fn a_passed_gate_row_records_its_date_machine_and_build() {
    for key in ["date", "machine", "crossfx_build"] {
        gate_refused_with(
            |g| {
                check_mut(g, "T-M5").remove(key);
            },
            &format!("T-M5: a passed gate row records its {key}"),
        );
    }
}

#[test]
fn the_record_is_parsed_strictly() {
    // A typo is no default: the key is refused.
    gate_refused_with(
        |g| {
            check_mut(g, "T-M1").insert("defaults_restored_mis".into(), true.into());
        },
        "defaults_restored_mis",
    );
    gate_refused_with(
        |g| {
            g.insert("bundle".into(), true.into());
        },
        "bundle",
    );
    // A value of the wrong type.
    gate_refused_with(
        |g| {
            check_mut(g, "T-M1").insert("defaults_restored_setup".into(), "true".into());
        },
        "does not parse",
    );
    // A placeholder date of §7.4's template.
    gate_refused_with(
        |g| {
            check_mut(g, "T-M1").insert("date".into(), "2026-12-..".into());
        },
        "is not YYYY-MM-DD",
    );
    gate_refused_with(
        |g| {
            check_mut(g, "T-M1").insert("date".into(), "2026-02-30".into());
        },
        "is not YYYY-MM-DD",
    );
    gate_refused_with(
        |g| {
            check_mut(g, "T-M1").insert("result".into(), "skipped".into());
        },
        "result 'skipped'",
    );
    gate_refused_with(
        |g| {
            check_mut(g, "T-M1").insert("memory_integrity".into(), "unknown".into());
        },
        "memory_integrity 'unknown'",
    );
    gate_refused_with(
        |g| {
            check_mut(g, "T-M1").insert("apo_step".into(), true.into());
        },
        "apo_step = true",
    );
    gate_refused_with(
        |g| {
            check_mut(g, "T-M1").insert(
                "machine".into(),
                "someone@example.com's PC: Windows 11".into(),
            );
        },
        "machine names a person",
    );
    gate_refused_with(
        |g| {
            check_mut(g, "T-M1").insert("crossfx_build".into(), "1.1.0-rc.1".into());
        },
        "crossfx_build '1.1.0-rc.1'",
    );
}

// ---- T-M8a: the release-level row T-R8 reads for every Windows release ----

#[test]
fn t_r8_needs_t_m8a_passed_for_every_windows_release() {
    let table = passed_gate(&pins());
    assert!(refusals(&table, t_m8a_refusals).is_empty());
    for result in ["failed", "pending"] {
        t_m8a_refused_with(
            |g| {
                check_mut(g, RELEASE_ROW).insert("result".into(), result.into());
            },
            "T-M8a is not passed",
        );
    }
    // not_performed only as the owner's record of 2026-12-01 (AGENTS.md §2.10, which replaces
    // ДР-6 (б)): another date, another decider or no reason is refused.
    t_m8a_refused_with(
        |g| owner_cut_record(g, RELEASE_ROW, "2026-12-08"),
        "T-M8a is not passed",
    );
    t_m8a_refused_with(
        |g| owner_cut_record(g, RELEASE_ROW, "2026-11-30"),
        "T-M8a is not the owner's not_performed record of 2026-12-01",
    );
    t_m8a_refused_with(
        |g| {
            owner_cut_record(g, RELEASE_ROW, CUT_DECISION_DATE);
            check_mut(g, RELEASE_ROW).insert("decided_by".into(), "claude".into());
        },
        "T-M8a is not passed",
    );
    t_m8a_refused_with(
        |g| {
            owner_cut_record(g, RELEASE_ROW, CUT_DECISION_DATE);
            check_mut(g, RELEASE_ROW).remove("reason");
        },
        "T-M8a is not passed",
    );
    t_m8a_refused_with(
        |g| {
            owner_cut_record(g, RELEASE_ROW, CUT_DECISION_DATE);
            check_mut(g, RELEASE_ROW).remove("decision_date");
        },
        "T-M8a is not passed",
    );
    // The owner's record of 2026-12-01 admits the release.
    let mut table = passed_gate(&pins());
    owner_cut_record(&mut table, RELEASE_ROW, CUT_DECISION_DATE);
    let found = refusals(&table, t_m8a_refusals);
    assert!(found.is_empty(), "{found:#?}");
    // ... and keeps its own form: release_required stays on the row.
    let mut table = passed_gate(&pins());
    owner_cut_record(&mut table, RELEASE_ROW, CUT_DECISION_DATE);
    check_mut(&mut table, RELEASE_ROW).remove("release_required");
    assert_refused(&gate(&table), "release_required = true is missing");
    t_m8a_refused_with(|g| remove_row(g, RELEASE_ROW), "T-M8a missing");
    // An exit code of the wrong severity, code 1 (taskkill /F), or no code.
    for code in ["0x00000001", "0x80000003", "0x40000015"] {
        t_m8a_refused_with(
            |g| {
                check_mut(g, RELEASE_ROW).insert("exit_code".into(), code.into());
            },
            "error-severity NTSTATUS",
        );
    }
    t_m8a_refused_with(
        |g| {
            check_mut(g, RELEASE_ROW).insert("exit_code".into(), "1".into());
        },
        "error-severity NTSTATUS",
    );
    t_m8a_refused_with(
        |g| {
            check_mut(g, RELEASE_ROW).remove("exit_code");
        },
        "error-severity NTSTATUS",
    );
    let mut table = passed_gate(&pins());
    check_mut(&mut table, RELEASE_ROW).insert("exit_code".into(), "0xc0000005".into());
    assert!(refusals(&table, t_m8a_refusals).is_empty());
    t_m8a_refused_with(
        |g| {
            check_mut(g, RELEASE_ROW).insert("restarted_with".into(), "--hide".into());
        },
        "restarted_with",
    );
    for n in [0, 2] {
        t_m8a_refused_with(
            |g| {
                check_mut(g, RELEASE_ROW).insert("restarts".into(), n.into());
            },
            "restarts is not 1",
        );
    }
    for key in ["n11_shown", "last_panic_file"] {
        t_m8a_refused_with(
            |g| {
                check_mut(g, RELEASE_ROW).insert(key.into(), false.into());
            },
            &format!("{key} is not true"),
        );
        t_m8a_refused_with(
            |g| {
                check_mut(g, RELEASE_ROW).remove(key);
            },
            &format!("{key} is not true"),
        );
    }
    for mode in ["cable", "none"] {
        let mut table = passed_gate(&pins());
        check_mut(&mut table, RELEASE_ROW).insert("effective_mode".into(), mode.into());
        assert!(refusals(&table, t_m8a_refusals).is_empty(), "{mode}");
    }
    t_m8a_refused_with(
        |g| {
            check_mut(g, RELEASE_ROW).insert("effective_mode".into(), "apo".into());
        },
        "no effective_mode of",
    );
    t_m8a_refused_with(
        |g| {
            check_mut(g, RELEASE_ROW).remove("effective_mode");
        },
        "no effective_mode",
    );
    t_m8a_refused_with(
        |g| {
            check_mut(g, RELEASE_ROW).remove("date");
        },
        "T-M8a: no date",
    );
}

#[test]
fn t_r8_needs_the_gate_build_put_back_after_the_crash_test_build_of_the_same_run() {
    t_m8a_refused_with(
        |g| {
            check_mut(g, RELEASE_ROW).insert(
                "restored_build".into(),
                "CI run 51234567890, 1.1.0-rc.1-crashtest".into(),
            );
        },
        "restored_build is a crash-test build",
    );
    t_m8a_refused_with(
        |g| {
            check_mut(g, RELEASE_ROW).insert(
                "crossfx_build".into(),
                "CI run 51234567890, 1.1.0-rc.1".into(),
            );
        },
        "is not the crash-test build",
    );
    t_m8a_refused_with(
        |g| {
            check_mut(g, RELEASE_ROW).insert(
                "restored_build".into(),
                "CI run 51234567891, 1.1.0-rc.1".into(),
            );
        },
        "not of the same CI run",
    );
    t_m8a_refused_with(
        |g| {
            check_mut(g, RELEASE_ROW).remove("restored_build");
        },
        "must both be",
    );
    // A repeat on the fixed commit's run: both builds of that run (§4.8, R4-2).
    let mut table = passed_gate(&pins());
    let c = check_mut(&mut table, RELEASE_ROW);
    c.insert(
        "crossfx_build".into(),
        "CI run 52000000001, 1.1.0-rc.2-crashtest".into(),
    );
    c.insert(
        "restored_build".into(),
        "CI run 52000000001, 1.1.0-rc.2".into(),
    );
    assert!(refusals(&table, t_m8a_refusals).is_empty());
    // T-M8a's fields belong to T-M8a alone.
    gate_refused_with(
        |g| {
            check_mut(g, "T-M7").insert("exit_code".into(), "0xC0000409".into());
        },
        "T-M7: exit_code is not a key of this row",
    );
    gate_refused_with(
        |g| {
            check_mut(g, RELEASE_ROW).remove("release_required");
        },
        "release_required = true is missing",
    );
}

#[test]
fn a_release_reads_t_m8a_with_bundle_false_and_the_whole_gate_with_bundle_true() {
    let mut facts = repository_manifest();
    let p = facts.pins.clone();
    // A record whose gate rows are still pending, T-M8a passed: a bundle = false release with a
    // Windows asset may go; a bundle = true one may not.
    let mut table = passed_gate(&p);
    for id in ["T-M1", "T-M4", "T-M5", "T-M6"] {
        let c = check_mut(&mut table, id);
        c.retain(|k, _| k == "id");
        c.insert("result".into(), "pending".into());
    }
    let record = from_table(&table).unwrap();
    facts.bundle = false;
    let found = release_refusals(&record, &facts, true);
    assert!(found.is_empty(), "{found:#?}");
    facts.bundle = true;
    facts.fork = "https://github.com/blackixxce12/fxsound-driver".into();
    facts.unpinned.clear();
    assert_refused(
        &release_refusals(&record, &facts, true),
        "T-M1 is not passed",
    );
    // T-M8a pending: every Windows release refused, bundle = false included; none without one.
    let mut table = passed_gate(&p);
    make_pending(&mut table, RELEASE_ROW);
    let record = from_table(&table).unwrap();
    facts.bundle = false;
    assert_refused(
        &release_refusals(&record, &facts, true),
        "T-M8a is not passed",
    );
    assert!(release_refusals(&record, &facts, false).is_empty());
    // T-M8a failed, or not performed without the owner's record of 2026-12-01: refused; with it:
    // admitted, bundle = false and bundle = true alike.
    for edit in [
        (|g: &mut Table| {
            check_mut(g, RELEASE_ROW).insert("result".into(), "failed".into());
        }) as fn(&mut Table),
        |g| owner_cut_record(g, RELEASE_ROW, "2026-12-02"),
    ] {
        let mut table = passed_gate(&p);
        edit(&mut table);
        let record = from_table(&table).unwrap();
        facts.bundle = false;
        assert_refused(
            &release_refusals(&record, &facts, true),
            "T-M8a is not passed",
        );
    }
    let mut table = passed_gate(&p);
    owner_cut_record(&mut table, RELEASE_ROW, CUT_DECISION_DATE);
    owner_cut_record(&mut table, "T-M5", CUT_DECISION_DATE);
    let record = from_table(&table).unwrap();
    for bundle in [false, true] {
        facts.bundle = bundle;
        let found = release_refusals(&record, &facts, true);
        assert!(found.is_empty(), "bundle = {bundle}: {found:#?}");
    }
    facts.bundle = false;
    // bundle = true needs the fork (OA1) and every SHA-256 (OA2) beside a passed record.
    let record = from_table(&passed_gate(&p)).unwrap();
    facts.bundle = true;
    assert!(release_refusals(&record, &facts, true).is_empty());
    facts.fork.clear();
    assert_refused(&release_refusals(&record, &facts, true), "fork");
    facts.fork = "https://github.com/blackixxce12/fxsound-driver".into();
    facts.unpinned = vec!["Installer/Drivers/Version14/win10/x64/fxvad.sys".into()];
    assert_refused(&release_refusals(&record, &facts, true), "has no SHA-256");
    // A stale record (a pin bump) is refused whatever bundle says.
    facts.bundle = false;
    facts.unpinned.clear();
    facts.pins.sys_git_blob = "f".repeat(40);
    assert_refused(&release_refusals(&record, &facts, false), "sys_git_blob");
}

// ---- the committed record ----

fn committed() -> Record {
    repository_record()
        .expect("packaging/windows/fxvad/release-gate.toml exists from W1 on (design §7.4)")
        .unwrap_or_else(|e| panic!("{e}"))
}

fn committed_row<'a>(r: &'a Record, id: &str) -> &'a Check {
    r.check
        .iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("release-gate.toml has no {id} row"))
}

#[test]
fn the_committed_record_keeps_its_form_and_names_the_manifests_pins() {
    let record = committed();
    let found = form_refusals(&record, &pins());
    assert!(found.is_empty(), "release-gate.toml: {found:#?}");
}

#[test]
fn the_committed_record_lists_every_row_of_section_7_4_once() {
    let record = committed();
    let mut ids: Vec<&str> = record.check.iter().map(|c| c.id.as_str()).collect();
    ids.sort_unstable();
    let mut want: Vec<&str> = GATE_ROWS
        .iter()
        .chain(PLANNED_ROWS.iter())
        .copied()
        .chain([RELEASE_ROW])
        .collect();
    want.sort_unstable();
    assert_eq!(
        ids, want,
        "W9 fills in the rows; it never has to invent one (§7.4, §8)"
    );
}

#[test]
fn the_committed_record_holds_the_owners_decisions_as_section_7_4_writes_them() {
    let record = committed();
    let p = pins();
    // T-M2 and T-M3 (2026-11-29) and T-M14 (2026-11-17) are decided; their rows are final now.
    let gate = gate_refusals(&record, &p);
    for id in ["T-M2", "T-M3", "T-M14"] {
        assert!(!gate.iter().any(|r| r.starts_with(id)), "{id}: {gate:#?}");
        assert_eq!(committed_row(&record, id).result, "not_performed");
    }
    let reason = |id: &str| committed_row(&record, id).reason.clone().unwrap();
    assert!(reason("T-M2").contains("https://github.com/fxsound2/fxsound-app/issues/701"));
    assert!(reason("T-M3").contains("https://github.com/fxsound2/fxsound-driver/issues/10"));
    assert!(reason("T-M14").contains("Windows 10"));
    assert_eq!(
        committed_row(&record, "T-M14").decision_date.as_deref(),
        Some("2026-11-17")
    );
    for id in ["T-M2", "T-M3", "T-M14"] {
        assert!(
            reason(id).contains("AGENTS.md §3.4"),
            "{id}: the reason cites the owner's decision"
        );
    }
    // The decision of 2026-12-01 (AGENTS.md §2.10): T-M5, T-M7–T-M12 and T-M8a not performed,
    // each the owner's record of that date with a reason that states the decision.
    for id in ["T-M5", RELEASE_ROW]
        .into_iter()
        .chain(PLANNED_ROWS.iter().copied())
    {
        let c = committed_row(&record, id);
        assert_eq!(c.result, "not_performed", "{id}");
        assert_eq!(c.decided_by.as_deref(), Some("owner"), "{id}");
        assert_eq!(c.decision_date.as_deref(), Some(CUT_DECISION_DATE), "{id}");
        let r = reason(id);
        for needle in [
            "one short driver check (T-M4, T-M1 and T-M6)",
            "AGENTS.md §2.10",
        ] {
            assert!(r.contains(needle), "{id}: the reason lacks {needle:?}: {r}");
        }
    }
    // T-M8a's reason also says that 18.4 ships and what checks it.
    let r = reason(RELEASE_ROW);
    for needle in ["18.4", "ships", "T-C15", "unit tests"] {
        assert!(r.contains(needle), "T-M8a's reason lacks {needle:?}: {r}");
    }
    assert!(
        t_m8a_refusals(&record).is_empty(),
        "{:#?}",
        t_m8a_refusals(&record)
    );
    // The short driver check's rows are the sitting's to fill: pending until it ran.
    for id in PERFORMED_ROWS {
        let result = committed_row(&record, id).result.as_str();
        assert!(
            result == "pending" || result == "passed" || result == "failed",
            "{id} is {result}: only the sitting decides it"
        );
    }
    // While they are pending, bundle = true is refused for each of them.
    for id in PERFORMED_ROWS {
        if committed_row(&record, id).result == "pending" {
            assert_refused(&gate, &format!("{id} is not passed (pending)"));
        }
    }
}

#[test]
fn the_committed_record_claims_no_check_that_has_not_run() {
    // While the manifest says bundle = false, no owner's sitting has been recorded yet by this
    // package: whatever W9 writes later, a row other than the owner's three decisions is either
    // pending or carries the date it ran.
    let record = committed();
    for c in &record.check {
        match c.result.as_str() {
            "pending" => {
                let extra: Vec<_> = [
                    c.date.is_some(),
                    c.defaults_restored_setup.is_some(),
                    c.defaults_restored_msi.is_some(),
                    c.msi_session0_matches_user.is_some(),
                    c.exit_code.is_some(),
                    c.restarts.is_some(),
                    c.n11_shown.is_some(),
                    c.last_panic_file.is_some(),
                ]
                .into_iter()
                .filter(|x| *x)
                .collect();
                assert!(
                    extra.is_empty(),
                    "{}: a pending row carries a result's fields",
                    c.id
                );
            }
            "not_performed" => {}
            _ => assert!(
                c.date.as_deref().is_some_and(release_gate::is_date),
                "{}: a {} row without its date",
                c.id,
                c.result
            ),
        }
    }
}

// ---- the release entry (T-R8, release.yml, package W4) ----

/// `CROSSFX_RELEASE_GATE=windows` or `=no-windows`: the record's half of T-R8 for this release.
/// Without the variable it passes and says so (the ordinary suite).
#[test]
fn the_release_gate_admits_this_release() {
    let windows_asset = match std::env::var("CROSSFX_RELEASE_GATE").as_deref() {
        Err(std::env::VarError::NotPresent) => {
            eprintln!("CROSSFX_RELEASE_GATE is not set: not a release run, nothing checked");
            return;
        }
        Ok("windows") => true,
        Ok("no-windows") => false,
        other => panic!("CROSSFX_RELEASE_GATE is {other:?}; expected windows or no-windows"),
    };
    let facts = repository_manifest();
    let record = committed();
    let found = release_refusals(&record, &facts, windows_asset);
    assert!(
        found.is_empty(),
        "T-R8: release-gate.toml does not admit this release (bundle = {}, Windows asset: \
         {windows_asset}): {found:#?}",
        facts.bundle
    );
    eprintln!(
        "T-R8: release-gate.toml admits this release (bundle = {}, Windows asset: {windows_asset})",
        facts.bundle
    );
}

/// The committed record admits a release with a Windows asset under the manifest as it stands
/// (T-M8a as the owner's record of 2026-12-01): what `release.yml` will find at the tag, short of
/// the `bundle = true` commit, which needs the sitting's rows besides.
#[test]
fn the_committed_record_admits_a_windows_release() {
    let facts = repository_manifest();
    let found = release_refusals(&committed(), &facts, true);
    assert!(found.is_empty(), "bundle = {}: {found:#?}", facts.bundle);
}
