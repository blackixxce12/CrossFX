//! The DLL search after `restrict_dll_search` (driver design rev 3 §3.2 item 7 (d)), in a child
//! process of its own, because the call changes the whole process's search: a DLL that lies only
//! in the current folder and on `PATH` loads before the call, and does not after it.
//!
//! The probe DLLs are copies of System32's `version.dll` under names nothing else uses, in the
//! test's scratch folder; nothing outside that folder is written.

#![cfg(windows)]

use std::path::PathBuf;
use std::process::Command;

use crossfx_core::test_support::ScratchDir;

/// The child's switch: the folder holding the probes.
const CHILD: &str = "CROSSFX_HARDENING_DLL_CHILD";

#[test]
fn after_the_restriction_only_system32_is_searched() {
    let scratch = ScratchDir::new("hardening-dll");
    let system32 = PathBuf::from(std::env::var_os("SystemRoot").expect("SystemRoot"))
        .join("System32")
        .join("version.dll");
    for probe in ["crossfxprobebefore.dll", "crossfxprobeafter.dll"] {
        std::fs::copy(&system32, scratch.path().join(probe)).expect("probe copied");
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut child_path = scratch.path().as_os_str().to_owned();
    child_path.push(";");
    child_path.push(path);
    let output = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "child_loads_the_probes",
            "--nocapture",
            "--test-threads=1",
        ])
        .current_dir(scratch.path())
        .env(CHILD, scratch.path())
        .env("PATH", child_path)
        .output()
        .expect("child runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "child failed:\n{stdout}");
    assert!(stdout.contains("BEFORE=loaded"), "{stdout}");
    assert!(stdout.contains("RESTRICTED=ok"), "{stdout}");
    assert!(stdout.contains("AFTER=not found"), "{stdout}");
}

/// The child of the test above: skipped unless [`CHILD`] is set.
#[test]
#[allow(unsafe_code)]
fn child_loads_the_probes() {
    use windows::Win32::Foundation::{ERROR_MOD_NOT_FOUND, FreeLibrary};
    use windows::Win32::System::LibraryLoader::LoadLibraryW;
    use windows_core::w;

    if std::env::var_os(CHILD).is_none() {
        return;
    }
    // SAFETY: a literal wide string; the module is freed at once.
    match unsafe { LoadLibraryW(w!("crossfxprobebefore.dll")) } {
        Ok(module) => {
            println!("BEFORE=loaded");
            // SAFETY: the module just loaded, freed once.
            let _ = unsafe { FreeLibrary(module) };
        }
        Err(error) => println!("BEFORE=failed {error}"),
    }
    match crossfx_hardening::dll::restrict_dll_search() {
        Ok(()) => println!("RESTRICTED=ok"),
        Err(refusal) => println!("RESTRICTED=failed {refusal}"),
    }
    // SAFETY: as above.
    match unsafe { LoadLibraryW(w!("crossfxprobeafter.dll")) } {
        Ok(module) => {
            println!("AFTER=loaded");
            // SAFETY: as above.
            let _ = unsafe { FreeLibrary(module) };
        }
        Err(error) if error.code() == ERROR_MOD_NOT_FOUND.to_hresult() => {
            println!("AFTER=not found");
        }
        Err(error) => println!("AFTER=failed {error}"),
    }
}
