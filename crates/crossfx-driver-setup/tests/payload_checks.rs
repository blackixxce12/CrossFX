//! The payload checks of `packaging/windows/build-windows.ps1` on made-up inputs (driver design
//! rev 3 §7.3; rev 2 §6.4): runs `packaging/windows/test-payload-checks.ps1`, which drives
//! `packaging/windows/payload-checks.ps1` — T-B2 over the `.msi`'s tables by folder, name and
//! feature and over the setup program's manifest of the files compiled in, T-B4 and T-B4m, T-B5
//! (FxSound LLC's old artwork by bytes and by decoded pixels), T-B6 over this crate's own binary
//! (its `/DEPENDENTLOADFLAG:0x800` and delay-loaded DLLs, as `build.rs` links them) and a copy
//! without the flag, T-B7, and the refusals of what a build may be given; T-B3 and T-B9 over
//! made-up administrative images (`check-msi-image.ps1`'s checks, its refusal to run `msiexec`
//! outside a GitHub-hosted runner), T-M10's second build and the gate's kit (T-B8). Nothing is
//! built, installed or run but the scripts and, for the refusals, `build-windows.ps1` and
//! `check-msi-image.ps1` stopping before they do anything. Windows only, as the scripts are
//! Windows PowerShell 5.1's.
#![cfg(windows)]

use std::path::Path;
use std::process::Command;

#[test]
fn the_payload_checks_pass_and_fail_what_they_must_on_made_up_inputs() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packaging/windows/test-payload-checks.ps1");
    let work = Path::new(env!("CARGO_TARGET_TMPDIR")).join("payload-checks-fixture");
    let helper = env!("CARGO_BIN_EXE_crossfx-driver-setup");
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
        .arg("-HelperExe")
        .arg(helper)
        .output()
        .expect("Windows PowerShell runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "test-payload-checks.ps1 failed ({}):\n{stdout}\n{stderr}",
        output.status
    );
    assert!(
        stdout.contains(" passed, 0 failed") && stdout.contains("ok   T-B6:"),
        "test-payload-checks.ps1 printed no summary or ran no T-B6 case:\n{stdout}\n{stderr}"
    );
}
