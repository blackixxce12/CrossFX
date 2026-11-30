//! T-I1's live half (driver design rev 2 §6.2): `crossfx-driver-setup plan --json` runs unelevated
//! and changes nothing — CrossFX's keys under `HKLM\SOFTWARE\CrossFX` and the helper's own view of
//! the devnodes and the driver store are the same before and after.
//!
//! Ignored: it runs the real helper against the machine's devices and registry. Read only, but the
//! rule is that nothing of the helper runs against a real system outside CI: the Windows runner
//! runs it (package W4, `cargo test -p crossfx-driver-setup --test live -- --ignored`), never a
//! developer's or the owner's machine.

#![cfg(windows)]

use std::process::Command;

fn plan_json() -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_crossfx-driver-setup"))
        .args(["plan", "--json"])
        .output()
        .expect("the helper runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("plan --json prints JSON")
}

fn crossfx_keys() -> String {
    let out = Command::new("reg")
        .args(["query", r"HKLM\SOFTWARE\CrossFX", "/s", "/reg:64"])
        .output()
        .expect("reg runs");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
#[ignore = "runs the real helper against this machine's devices and registry (read only): CI's \
            Windows runner only (W4), never a developer's or the owner's PC"]
fn t_i1_plan_json_runs_unelevated_and_changes_nothing() {
    let keys_before = crossfx_keys();
    let first = plan_json();
    let second = plan_json();
    assert_eq!(
        crossfx_keys(),
        keys_before,
        "CrossFX's keys under HKLM changed"
    );
    for part in ["devnodes", "staged", "record"] {
        assert_eq!(
            first[part], second[part],
            "{part} changed between two plans"
        );
    }
    assert!(first["decision"]["exit"].is_u64());
}
