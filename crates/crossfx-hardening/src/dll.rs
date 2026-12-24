//! The DLL search of an elevated helper (driver design rev 2 §3.2.1 "DLL loading", rev 3 §3.2
//! item 7 (d); the APO design §4.2).
//!
//! Windows looks for a DLL that is not a KnownDLL in the executable's own folder first. The setup
//! runs the read-only `plan` from Inno's `{tmp}`, and anything a user could drop beside an elevated
//! image would be loaded with an administrator's rights. Three things close it, and this module is
//! the reference for all three:
//!
//! - the helper is linked with `/DEPENDENTLOADFLAG:0x800` ([`DEPENDENT_LOAD_FLAG`],
//!   `LOAD_LIBRARY_SEARCH_SYSTEM32` for its static imports);
//! - the DLLs it needs that are not KnownDLLs are delay-loaded ([`DELAY_LOADED`]);
//! - its first call is [`restrict_dll_search`], `SetDefaultDllDirectories(
//!   LOAD_LIBRARY_SEARCH_SYSTEM32)`, before any delay-loaded import runs, so that every later load
//!   looks in System32 only.
//!
//! Only the helpers call it: the APO's DLL runs inside audiodg and never makes a process-wide
//! loader call (the APO design's T-A14). CI's import-table check (T-B6, package W4) asserts the
//! link flag and that every import outside [`DELAY_LOADED`] is a KnownDLL or an api-set.

use windows::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};

use crate::Refusal;

/// The value of the helpers' `/DEPENDENTLOADFLAG` link flag: `LOAD_LIBRARY_SEARCH_SYSTEM32`.
pub const DEPENDENT_LOAD_FLAG: u32 = 0x800;

/// The DLLs a helper delay-loads because they are not KnownDLLs (rev 2 §3.2.1; the KnownDLLs list
/// read on the owner's PC has `setupapi`, `advapi32`, `ole32`, `combase` and `shell32`, and none of
/// these). `wtsapi32.dll` is the driver helper's session-user read for the first defaults (driver
/// design rev 3 §3.2 item 9, D28); `propsys.dll` reads a cable's name out of its property store, for
/// the removal that puts Windows' own names back (`crossfx_policy`). Every one is imported by the driver helper: a listed DLL it calls
/// nothing of makes the linker warn (LNK4199) and drop the flag, so `wintrust.dll` and `crypt32.dll`
/// are not listed (1.2.0's APO helper adds what it calls; wave 5).
pub const DELAY_LOADED: [&str; 5] = [
    "newdev.dll",
    "msi.dll",
    "cfgmgr32.dll",
    "wtsapi32.dll",
    "propsys.dll",
];

/// `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)`: from here on this process loads DLLs
/// from System32 only. A helper's first call; a failure refuses the run (exit 10), because the
/// helper would otherwise go on with the unsafe search.
#[allow(unsafe_code)]
pub fn restrict_dll_search() -> Result<(), Refusal> {
    // SAFETY: a flag value; the call changes this process's DLL search and nothing else.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) }.map_err(|error| {
        Refusal::System {
            call: "SetDefaultDllDirectories",
            code: error.code().0.cast_unsigned() & 0xFFFF,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_flag_is_the_system32_search() {
        assert_eq!(DEPENDENT_LOAD_FLAG, LOAD_LIBRARY_SEARCH_SYSTEM32.0);
    }

    #[test]
    fn the_delay_loaded_list_holds_no_known_dll_and_no_duplicate() {
        // These are KnownDLLs: loading one never searches the image's folder, and delay-loading it
        // would only hide it from the import-table check.
        for known in [
            "kernel32.dll",
            "advapi32.dll",
            "setupapi.dll",
            "ole32.dll",
            "shell32.dll",
        ] {
            assert!(!DELAY_LOADED.contains(&known), "{known}");
        }
        let mut sorted = DELAY_LOADED.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), DELAY_LOADED.len());
        assert!(
            DELAY_LOADED
                .iter()
                .all(|dll| *dll == dll.to_ascii_lowercase())
        );
    }
}
