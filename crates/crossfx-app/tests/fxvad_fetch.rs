//! T-B1 on local fixtures (driver design rev 3 §7.3, §2.4, D27): runs
//! `packaging/windows/fxvad/test-fetch-fxvad.ps1`, which drives `packaging/windows/fetch-fxvad.ps1`
//! against a made-up driver package and a made-up source repository in this test's scratch
//! directory — the CRLF placement and its `placed_*` checks, the catalog check that fails the
//! build (and the LF form it must reject), the blob, size and SHA-256 checks, the INF's facts, the
//! refusals for the repository's own manifest and the source archive. Nothing is downloaded: every
//! fetch it starts runs with `CROSSFX_FXVAD_NO_NETWORK=1`, and no byte of FxSound LLC's driver is
//! read. Windows only, as the script is Windows PowerShell 5.1's.
#![cfg(windows)]

use std::path::Path;
use std::process::Command;

#[test]
fn fetch_fxvad_passes_and_fails_what_it_must_on_its_fixtures() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packaging/windows/fxvad/test-fetch-fxvad.ps1");
    let work = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fxvad-fetch-fixture");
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
        "test-fetch-fxvad.ps1 failed ({}):\n{stdout}\n{stderr}",
        output.status
    );
    assert!(
        stdout.contains(" passed, 0 failed"),
        "test-fetch-fxvad.ps1 printed no summary:\n{stdout}\n{stderr}"
    );
}
