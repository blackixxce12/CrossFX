//! The build of `crossfx_msi_actions.dll`: its static imports resolved from System32 only
//! (`/DEPENDENTLOADFLAG:0x800`, `LOAD_LIBRARY_SEARCH_SYSTEM32`), as the helper's are. Windows
//! Installer loads the DLL from a temporary copy in its own folder; `msi.dll`, the one import that
//! is not a KnownDLL, is already loaded in that process. What the APO helper's `offer` needs beside
//! the KnownDLLs is delay-loaded, as in the helper (`crates/crossfx-apo-setup/build.rs`): the
//! actions that do not ask it load nothing of it. msiexec.exe is in System32 itself, so the search
//! for them starts there. A Linux build gets nothing of this.

/// `crates/crossfx-apo-setup/build.rs`'s list; a test holds the two together.
const DELAY_LOADED: [&str; 2] = ["cfgmgr32.dll", "wtsapi32.dll"];

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo::rustc-link-arg-cdylib=/DEPENDENTLOADFLAG:0x800");
        for dll in DELAY_LOADED {
            println!("cargo::rustc-link-arg-cdylib=/DELAYLOAD:{dll}");
        }
        println!("cargo::rustc-link-arg-cdylib=delayimp.lib");
    }
}
