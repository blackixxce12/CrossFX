//! T-R9 on local fixtures (driver design rev 3 §2.10; rev 2 §2.10, §6.4): runs
//! `packaging/windows/fxvad/test-check-fxvad-drift.ps1`, which drives
//! `packaging/windows/check-fxvad-drift.ps1` — the drift job's check — against made-up answers of
//! GitHub's API in this test's scratch directory: another blob or size in a watched folder, a new
//! or a missing file, a new INF with CR bytes (which the CRLF placement would refuse) and one
//! without, a moved tag, the moving tag off the pinned commit, a tag of a higher version, a read
//! that fails, and the refusals that keep the fixture mode off the repository's own files and the
//! network off this machine. Nothing is read from the network (every run sets
//! `CROSSFX_FXVAD_NO_NETWORK=1`). Windows only, as the script is Windows PowerShell 5.1's.
#![cfg(windows)]

use std::path::Path;
use std::process::Command;

#[test]
fn the_drift_check_finds_what_it_must_on_its_fixtures() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packaging/windows/fxvad/test-check-fxvad-drift.ps1");
    let work = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fxvad-drift-fixture");
    let system_root = std::env::var_os("SystemRoot").expect("SystemRoot is set on Windows");
    let powershell =
        Path::new(&system_root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    // Unset, Windows PowerShell 5.1 builds its own module path. Inherited from a PowerShell 7
    // parent (GitHub's Windows runners run steps in pwsh), it would find 7's modules first, and
    // Get-FileHash, a function of 5.1's Microsoft.PowerShell.Utility module, is then "not
    // recognized" (the second CI run, 2026-12-06).
    let output = Command::new(powershell)
        .env_remove("PSModulePath")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&script)
        .arg("-WorkDir")
        .arg(&work)
        .output()
        .expect("Windows PowerShell runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "test-check-fxvad-drift.ps1 failed ({}):\n{stdout}\n{stderr}",
        output.status
    );
    assert!(
        stdout.contains(" passed, 0 failed"),
        "test-check-fxvad-drift.ps1 printed no summary:\n{stdout}\n{stderr}"
    );
}
