//! What "Save diagnostics…" ([`crate::diagnostics`]) says of this Windows, read and left alone.

use std::path::{Path, PathBuf};

use windows::Win32::Storage::FileSystem::GetShortPathNameW;
use windows::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::core::{HSTRING, PCWSTR};

/// `Program Files\CrossFX`, from the known-folder API (never an environment variable an unelevated
/// caller could set): the one folder the installers use and the driver helper's place check
/// accepts.
#[must_use]
pub fn program_files_crossfx() -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    use windows::core::PWSTR;
    // SAFETY: a known folder id and no token; the returned string is ours to free once copied.
    let path: PWSTR =
        unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None) }.ok()?;
    // SAFETY: a NUL-terminated wide string the call allocated.
    let text = unsafe { path.to_string() }.ok()?;
    // SAFETY: allocated by the shell with the COM allocator, freed once.
    unsafe { CoTaskMemFree(Some(path.0.cast_const().cast())) };
    Some(PathBuf::from(text).join(crossfx_core::identity::PRODUCT))
}

/// The name of the driver helper in `Program Files\CrossFX` (also `crossfx-driver-setup.exe` in
/// the installers and the helper's own image name).
pub const DRIVER_HELPER_EXE: &str = "crossfx-driver-setup.exe";

/// `<Program Files>\CrossFX\crossfx-driver-setup.exe`, or `None` when Program Files cannot be
/// resolved.
#[must_use]
pub fn driver_setup_exe() -> Option<PathBuf> {
    program_files_crossfx().map(|dir| dir.join(DRIVER_HELPER_EXE))
}

/// Whether the bundled FxSound driver package is on disk beside the installed CrossFX:
/// `drivers\fxvad\x64\fxvad.inf`, `fxvad.sys` and `fxvadntamd64.cat`.
#[must_use]
pub fn driver_package_present() -> bool {
    let Some(dir) = program_files_crossfx() else {
        return false;
    };
    let x64 = dir.join("drivers").join("fxvad").join("x64");
    ["fxvad.inf", "fxvad.sys", "fxvadntamd64.cat"]
        .iter()
        .all(|file| x64.join(file).is_file())
}

/// What the current installation offers the driver actions: the helper and the bundled package
/// on disk, read once at start-up (`crate::app::driver_setup::DriverSetupAvailability`).
#[must_use]
pub fn driver_setup_availability() -> crate::app::driver_setup::DriverSetupAvailability {
    crate::app::driver_setup::DriverSetupAvailability {
        helper_present: driver_setup_exe().is_some_and(|path| path.is_file()),
        package_present: driver_package_present(),
    }
}

/// Where Windows keeps its own name and numbers.
const CURRENT_VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
/// Where it keeps the environment of every process, the processor's own architecture in it.
const ENVIRONMENT: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";

/// The text `name` of `HKLM\key`.
fn text(key: &str, name: &str) -> Option<String> {
    let mut text = [0_u16; 256];
    let mut bytes = size_of_val(&text) as u32;
    // SAFETY: the strings and the buffer outlive the call, the buffer with its length in bytes.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(key),
            &HSTRING::from(name),
            RRF_RT_REG_SZ,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&raw mut bytes),
        )
    }
    .ok()
    .ok()?;
    let end = text.iter().position(|&unit| unit == 0)?;
    Some(String::from_utf16_lossy(&text[..end]))
}

/// The number `name` of `HKLM\key`.
fn number(key: &str, name: &str) -> Option<u32> {
    let mut number = 0_u32;
    let mut bytes = 4_u32;
    // SAFETY: as in `text`.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(key),
            &HSTRING::from(name),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut number).cast()),
            Some(&raw mut bytes),
        )
    }
    .ok()
    .ok()?;
    Some(number)
}

/// Windows' build number: 22000 and above is Windows 11.
#[must_use]
pub fn build() -> Option<u32> {
    text(CURRENT_VERSION, "CurrentBuildNumber")?.parse().ok()
}

/// Windows' edition, version, build and processor architecture. (`ProductName` still says
/// "Windows 10" on Windows 11: the build, 22000 and above, tells them apart.)
#[must_use]
pub fn describe() -> String {
    let unknown = || "unknown".to_owned();
    let build = text(CURRENT_VERSION, "CurrentBuildNumber").unwrap_or_else(unknown);
    let product = text(CURRENT_VERSION, "ProductName").unwrap_or_else(unknown);
    let product = if build.parse::<u32>().is_ok_and(|build| build >= 22000) {
        product.replacen("Windows 10", "Windows 11", 1)
    } else {
        product
    };
    format!(
        "{product}\nversion {}, build {build}.{}\nprocessor {}",
        text(CURRENT_VERSION, "DisplayVersion")
            .or_else(|| text(CURRENT_VERSION, "ReleaseId"))
            .unwrap_or_else(unknown),
        number(CURRENT_VERSION, "UBR").unwrap_or(0),
        text(ENVIRONMENT, "PROCESSOR_ARCHITECTURE").unwrap_or_else(unknown),
    )
}

/// `path` with every long name in its short (8.3) form, as some programs write it; `None` where it
/// has none.
#[must_use]
pub fn short_path(path: &Path) -> Option<String> {
    let path = super::wide(path);
    let mut short = [0_u16; 512];
    // SAFETY: `path` is NUL-terminated; both outlive the call.
    let length = unsafe { GetShortPathNameW(PCWSTR(path.as_ptr()), Some(&mut short)) } as usize;
    (length > 0)
        .then(|| short.get(..length).map(String::from_utf16_lossy))
        .flatten()
}
