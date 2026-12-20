//! The build of `crossfx-apo-setup.exe` (APO design rev 4 R4-D41, R4-D43):
//!
//! * the version information and the `asInvoker` manifest
//!   (`assets/windows/crossfx-apo-setup.exe.manifest`);
//! * the DLL search as a build invariant: `/DEPENDENTLOADFLAG:0x800` (`LOAD_LIBRARY_SEARCH_SYSTEM32`
//!   for the static imports) and `/DELAYLOAD` for the DLLs the helper calls that are not KnownDLLs
//!   (`cfgmgr32.dll`, `wtsapi32.dll`), with `delayimp.lib`, so that nothing of theirs loads before
//!   `main`'s first call, `SetDefaultDllDirectories` (the hardening crate's `dll`). Every other
//!   import is a KnownDLL (advapi32, kernel32, ole32, ntdll, shell32…) or an api-set.
//!
//! What embeds resources decides on the target (`CARGO_CFG_TARGET_OS`), as the driver helper's
//! build script: a Linux host gets the link flags only on Windows and no resource compile.

use std::path::PathBuf;

/// The DLLs delay-loaded because they are not KnownDLLs. Unlike the driver helper's list, only
/// the two this helper calls: a listed DLL it calls nothing of makes the linker warn (LNK4199).
const DELAY_LOADED: [&str; 2] = ["cfgmgr32.dll", "wtsapi32.dll"];

/// `crossfx_hardening::dll::DEPENDENT_LOAD_FLAG`.
const DEPENDENT_LOAD_FLAG: u32 = 0x800;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo::rustc-link-arg-bins=/DEPENDENTLOADFLAG:{DEPENDENT_LOAD_FLAG:#x}");
        for dll in DELAY_LOADED {
            println!("cargo::rustc-link-arg-bins=/DELAYLOAD:{dll}");
        }
        println!("cargo::rustc-link-arg-bins=delayimp.lib");
    }
    resources::embed(&repo_root());
}

/// The repository root: `crates/crossfx-apo-setup` is two levels below it.
fn repo_root() -> PathBuf {
    let dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    dir.ancestors()
        .nth(2)
        .expect("crates/crossfx-apo-setup is two levels below the root")
        .to_path_buf()
}

#[cfg(windows)]
mod resources {
    use std::path::Path;

    const BINARY: &str = "crossfx-apo-setup";
    const COMPANY: &str = "CrossFX contributors";
    const PRODUCT: &str = "CrossFX";
    const DESCRIPTION: &str = "CrossFX APO setup";
    const COPYRIGHT: &str = "Copyright \u{a9} CrossFX contributors. Free software under the GNU \
        Affero General Public License, version 3 or later; it comes with ABSOLUTELY NO WARRANTY.";
    const LANGUAGE: u16 = 0x0409;

    pub fn embed(root: &Path) {
        let manifest = root
            .join("assets")
            .join("windows")
            .join("crossfx-apo-setup.exe.manifest");
        println!("cargo::rerun-if-changed={}", manifest.display());
        let manifest = manifest
            .to_str()
            .unwrap_or_else(|| panic!("{} is not valid Unicode", manifest.display()))
            .to_owned();
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_language(LANGUAGE)
            .set("CompanyName", COMPANY)
            .set("ProductName", PRODUCT)
            .set("FileDescription", DESCRIPTION)
            .set("InternalName", BINARY)
            .set("OriginalFilename", &format!("{BINARY}.exe"))
            .set("LegalCopyright", COPYRIGHT)
            .set_manifest_file(&manifest);
        if let Err(err) = resource.compile_for(BINARY) {
            panic!("could not compile the Windows resources of {BINARY}.exe: {err}");
        }
    }
}

#[cfg(not(windows))]
mod resources {
    pub fn embed(_root: &std::path::Path) {}
}
