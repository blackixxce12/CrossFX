//! T-C14's decoy DLL (driver design rev 2 §6.3, R26): a DLL that only marks that it was loaded.
//! The leg copies the published helper into a folder beside four copies of it named newdev.dll,
//! cfgmgr32.dll, msi.dll and bcryptprimitives.dll and runs the helper's `plan`: with
//! `/DEPENDENTLOADFLAG:0x800` and `SetDefaultDllDirectories` none of them may load, so no
//! `<name>.dll.loaded` may appear beside them. A control copy loaded on purpose shows that a
//! decoy which does load leaves its mark.
//!
//! Built by the windows-driver-legs job only, with rustc alone (not a crate of the workspace, never
//! shipped):
//!
//! ```text
//! rustc --edition 2021 --crate-type cdylib -C panic=abort -C opt-level=2
//!       -C target-feature=+crt-static -o decoy.dll packaging/windows/decoy-dll.rs
//! ```
//!
//! It uses nothing of the standard library at run time and imports from kernel32.dll alone (the
//! leg checks the import table with payload-checks.ps1 before it trusts a "no mark"): a decoy that
//! imported, say, bcryptprimitives.dll would fail to load as that very DLL before its DllMain ran,
//! and leave no mark for the wrong reason.
#![allow(non_snake_case, clippy::missing_safety_doc)]

use core::ffi::c_void;
use core::ptr::null_mut;

type Handle = *mut c_void;

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleFileNameW(module: Handle, name: *mut u16, size: u32) -> u32;
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: *mut c_void,
        disposition: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    fn CloseHandle(handle: Handle) -> i32;
}

const DLL_PROCESS_ATTACH: u32 = 1;
const GENERIC_WRITE: u32 = 0x4000_0000;
const CREATE_ALWAYS: u32 = 2;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const SUFFIX: [u16; 7] = [
    b'.' as u16,
    b'l' as u16,
    b'o' as u16,
    b'a' as u16,
    b'd' as u16,
    b'e' as u16,
    b'd' as u16,
];
const CAPACITY: usize = 1024;

/// On the process attach: `<this DLL's own path>.loaded`, an empty file. Kernel32 calls only, which
/// the loader lock allows. Always TRUE: the load goes on, and whatever the decoy lacks fails later.
#[no_mangle]
pub unsafe extern "system" fn DllMain(module: Handle, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        let mut path = [0u16; CAPACITY];
        let room = (CAPACITY - SUFFIX.len() - 1) as u32;
        let length = GetModuleFileNameW(module, path.as_mut_ptr(), room) as usize;
        if length > 0 && length < room as usize {
            path[length..length + SUFFIX.len()].copy_from_slice(&SUFFIX);
            path[length + SUFFIX.len()] = 0;
            let file = CreateFileW(
                path.as_ptr(),
                GENERIC_WRITE,
                0,
                null_mut(),
                CREATE_ALWAYS,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            );
            if file as isize != -1 {
                CloseHandle(file);
            }
        }
    }
    1
}
