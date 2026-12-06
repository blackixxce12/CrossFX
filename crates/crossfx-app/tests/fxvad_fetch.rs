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
    // GitHub's Windows runner (CI run 47709895686): its console input code page is UTF-8, and
    // .NET Framework's `Process.Start` writes that encoding's preamble into every redirected
    // standard input, so `git cat-file --batch` once read EF BB BF before the first id. The case
    // that sets the same encoding in the fetch's process must have run and passed.
    assert!(
        stdout.contains(
            "ok   source zip: the same archive when the console input encoding is UTF-8 with a preamble"
        ),
        "test-fetch-fxvad.ps1 did not pass its source-archive case with a UTF-8 preamble on \
         standard input:\n{stdout}\n{stderr}"
    );
}

/// No packaging script writes to a child's redirected standard input: in Windows PowerShell 5.1
/// the first bytes there are the console input encoding's preamble wherever that encoding has one
/// (GitHub's Windows runner), so the child does not read what the script wrote. Only the test
/// scripts (`test-*.ps1`) may: test-fetch-fxvad.ps1 does, to prove exactly that.
#[test]
fn no_packaging_script_writes_to_a_childs_standard_input() {
    fn visit(dir: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).expect("the packaging folder reads") {
            let path = entry.expect("a directory entry").path();
            if path.is_dir() {
                visit(&path, found);
                continue;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.to_ascii_lowercase().ends_with(".ps1") || name.starts_with("test-") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("the script reads");
            if text.contains("RedirectStandardInput") || text.contains("StandardInput.") {
                found.push(path.display().to_string());
            }
        }
    }
    let mut found = Vec::new();
    visit(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging"),
        &mut found,
    );
    assert!(
        found.is_empty(),
        "these scripts write to a child's redirected standard input: {found:?}"
    );
}
