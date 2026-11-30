//! The DLL search after `restrict_dll_search` (driver design rev 3 §3.2 item 7 (d)), in a child
//! process of its own, because the call changes the whole process's search: a DLL that lies only
//! in the current folder, on `PATH`, or beside the image itself loads before the call, and does
//! not after it.
//!
//! The image's own folder is the vector that matters most — `plan` runs from Inno's `{tmp}`, and a
//! DLL dropped beside an elevated image would load from there (pb5) — so the child is a copy of
//! this test binary in a folder of its own, with probes beside it, started from another folder.
//!
//! The probe DLLs are copies of System32's `version.dll` under names nothing else uses, in the
//! test's scratch folder; nothing outside that folder is written.

#![cfg(windows)]

use std::path::PathBuf;
use std::process::Command;

use crossfx_core::test_support::ScratchDir;

/// The child's switch: the folder holding the probes.
const CHILD: &str = "CROSSFX_HARDENING_DLL_CHILD";

/// Each probe, and the folder it lies in: the current folder and `PATH`, or the image's folder.
const PROBES: [(&str, bool); 4] = [
    ("crossfxprobebefore.dll", false),
    ("crossfxprobeafter.dll", false),
    ("crossfxprobeimagebefore.dll", true),
    ("crossfxprobeimageafter.dll", true),
];

#[test]
fn after_the_restriction_only_system32_is_searched() {
    let scratch = ScratchDir::new("hardening-dll");
    let system32 = PathBuf::from(std::env::var_os("SystemRoot").expect("SystemRoot"))
        .join("System32")
        .join("version.dll");
    let work = scratch.path().join("work");
    let image_dir = scratch.path().join("image");
    std::fs::create_dir_all(&work).expect("work folder");
    std::fs::create_dir_all(&image_dir).expect("image folder");
    for (probe, beside_image) in PROBES {
        let folder = if beside_image { &image_dir } else { &work };
        std::fs::copy(&system32, folder.join(probe)).expect("probe copied");
    }
    // The child is a copy of this test binary, so that its image folder holds the image probes.
    let this = std::env::current_exe().expect("test binary");
    let child = image_dir.join(this.file_name().expect("a file name"));
    std::fs::copy(&this, &child).expect("test binary copied");
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut child_path = work.as_os_str().to_owned();
    child_path.push(";");
    child_path.push(path);
    let output = Command::new(&child)
        .args([
            "--exact",
            "child_loads_the_probes",
            "--nocapture",
            "--test-threads=1",
        ])
        .current_dir(&work)
        .env(CHILD, &work)
        .env("PATH", child_path)
        .output()
        .expect("child runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "child failed:\n{stdout}");
    assert!(stdout.contains("BEFORE=loaded"), "{stdout}");
    assert!(stdout.contains("IMAGEBEFORE=loaded"), "{stdout}");
    assert!(stdout.contains("RESTRICTED=ok"), "{stdout}");
    assert!(stdout.contains("AFTER=not found"), "{stdout}");
    assert!(stdout.contains("IMAGEAFTER=not found"), "{stdout}");
}

/// Load `name`, say how it went under `label`, free it.
#[allow(unsafe_code)]
fn probe(label: &str, name: &str) {
    use windows::Win32::Foundation::{ERROR_MOD_NOT_FOUND, FreeLibrary};
    use windows::Win32::System::LibraryLoader::LoadLibraryW;
    use windows_core::PCWSTR;

    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: a NUL-terminated wide string that outlives the call; the module is freed at once.
    match unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) } {
        Ok(module) => {
            println!("{label}=loaded");
            // SAFETY: the module just loaded, freed once.
            let _ = unsafe { FreeLibrary(module) };
        }
        Err(error) if error.code() == ERROR_MOD_NOT_FOUND.to_hresult() => {
            println!("{label}=not found");
        }
        Err(error) => println!("{label}=failed {error}"),
    }
}

/// The child of the test above: skipped unless [`CHILD`] is set.
#[test]
fn child_loads_the_probes() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    probe("BEFORE", "crossfxprobebefore.dll");
    probe("IMAGEBEFORE", "crossfxprobeimagebefore.dll");
    match crossfx_hardening::dll::restrict_dll_search() {
        Ok(()) => println!("RESTRICTED=ok"),
        Err(refusal) => println!("RESTRICTED=failed {refusal}"),
    }
    probe("AFTER", "crossfxprobeafter.dll");
    probe("IMAGEAFTER", "crossfxprobeimageafter.dll");
}
