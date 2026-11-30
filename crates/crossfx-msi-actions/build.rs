//! The build of `crossfx_msi_actions.dll`: its static imports resolved from System32 only
//! (`/DEPENDENTLOADFLAG:0x800`, `LOAD_LIBRARY_SEARCH_SYSTEM32`), as the helper's are. Windows
//! Installer loads the DLL from a temporary copy in its own folder; `msi.dll`, the one import that
//! is not a KnownDLL, is already loaded in that process. A Linux build gets nothing of this.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo::rustc-link-arg-cdylib=/DEPENDENTLOADFLAG:0x800");
    }
}
