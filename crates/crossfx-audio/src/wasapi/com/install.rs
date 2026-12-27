//! What CrossFX's installers and the system say about the FxSound driver's install, read only and
//! without elevation (the driver design §3.1, §3.2 item 8, §4.1): CrossFX's record and its
//! installers' values under `HKLM\SOFTWARE\CrossFX` (CrossFX's own keys, 64-bit view), whether
//! Windows Installer has the original FxSound registered by its UpgradeCode, whether the machine is
//! ARM64, and when Windows booted.
//!
//! Nothing of the original FxSound's own is read: not its files, not its keys, not its settings —
//! only Windows Installer's answer to "is a product of this UpgradeCode installed".
//!
//! The edition is trusted only for the installed `crossfx.exe` (D18): this process's image is
//! `<Program Files>\CrossFX\crossfx.exe`, the folder named by the known-folder API, never by the
//! `ProgramFiles` variable. The elevated helper's stricter place check is the hardening crate's
//! (W2); the app only reads.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crossfx_core::DeviceDirection;
use crossfx_core::audio_mode::Edition;
use crossfx_core::fxvad::{self, RegValue};
use windows::Win32::Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows::Win32::System::ApplicationInstallationAndServicing::{
    INSTALLPROPERTY_PRODUCTSTATE, MSIINSTALLCONTEXT_MACHINE, MsiEnumRelatedProductsW,
    MsiGetProductInfoExW,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, REG_BINARY, REG_DWORD, REG_MULTI_SZ, REG_QWORD, REG_SZ, REG_VALUE_TYPE,
    RRF_RT_ANY, RRF_SUBKEY_WOW6464KEY, RegGetValueW,
};
use windows::Win32::System::SystemInformation::{
    GetSystemTimeAsFileTime, GetTickCount, GetTickCount64, IMAGE_FILE_MACHINE,
    IMAGE_FILE_MACHINE_ARM64,
};
use windows::Win32::System::Threading::{GetCurrentProcess, IsWow64Process2};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows_core::{PCWSTR, PWSTR};

use super::cfgmgr;
use crate::wasapi::driver::InstallFacts;
use crate::wasapi::likely;

/// Where Windows keeps every audio endpoint, under `HKLM`: only ever read
/// ([`last_default`], `super::effects`).
pub(super) const ENDPOINTS_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio";

/// `text` as a NUL-terminated wide string.
pub(super) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Value `name` of `HKLM\<key>` in the 64-bit view, as [`RegValue`]; `None` when it is not there
/// or of a type the record does not use.
pub(super) fn value(key: &str, name: &str) -> Option<RegValue> {
    let (kind, bytes) = raw(key, name)?;
    decode(kind, &bytes)
}

/// Value `name` of `HKLM\<key>` in the 64-bit view: its type and its bytes.
#[allow(unsafe_code)]
pub(super) fn raw(key: &str, name: &str) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
    let key = wide(key);
    let name = wide(name);
    let flags = RRF_RT_ANY | RRF_SUBKEY_WOW6464KEY;
    let mut kind = REG_VALUE_TYPE(0);
    let mut size = 0_u32;
    // SAFETY: a size query; `key` and `name` are NUL-terminated wide strings that outlive the call,
    // `kind` and `size` locals.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            flags,
            Some(&raw mut kind),
            None,
            Some(&raw mut size),
        )
    };
    if result != ERROR_SUCCESS {
        return None;
    }
    // Two bytes more than asked: room for the terminators `RegGetValueW` adds to a string.
    let mut buffer = vec![0_u8; size as usize + 4];
    let mut size = u32::try_from(buffer.len()).ok()?;
    // SAFETY: `buffer` holds `size` bytes; the rest as above.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            flags,
            Some(&raw mut kind),
            Some(buffer.as_mut_ptr().cast()),
            Some(&raw mut size),
        )
    };
    if result != ERROR_SUCCESS {
        return None;
    }
    buffer.truncate(size as usize);
    Some((kind, buffer))
}

/// When Windows last used the endpoint `id` as the default of any role, by the `Role:N` values it
/// keeps under [`ENDPOINTS_KEY`]: undocumented, read only, and nothing unless one reads as a time
/// ([`likely::time`]).
pub(crate) fn last_default(id: &str, direction: DeviceDirection) -> Option<u64> {
    let (_, guid) = id.rsplit_once('.')?;
    let flow = match direction {
        DeviceDirection::Output => "Render",
        DeviceDirection::Input => "Capture",
    };
    let key = format!(r"{ENDPOINTS_KEY}\{flow}\{guid}");
    (0..3)
        .filter_map(|role| {
            let (kind, bytes) = raw(&key, &format!("Role:{role}"))?;
            (kind == REG_BINARY).then(|| likely::time(&bytes)).flatten()
        })
        .max()
}

/// A registry value's bytes as [`RegValue`] (pure).
pub(crate) fn decode(kind: REG_VALUE_TYPE, bytes: &[u8]) -> Option<RegValue> {
    let words = || -> Vec<u16> {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect()
    };
    match kind {
        REG_DWORD => Some(RegValue::Dword(u32::from_le_bytes(
            bytes.get(..4)?.try_into().ok()?,
        ))),
        REG_QWORD => Some(RegValue::Qword(u64::from_le_bytes(
            bytes.get(..8)?.try_into().ok()?,
        ))),
        REG_SZ => Some(RegValue::Sz(
            cfgmgr::strings(&words())
                .into_iter()
                .next()
                .unwrap_or_default(),
        )),
        REG_MULTI_SZ => Some(RegValue::MultiSz(cfgmgr::strings(&words()))),
        _ => None,
    }
}

/// Whether this process's image is the installed `crossfx.exe`: `<Program Files>\CrossFX\
/// crossfx.exe`, both paths resolved, compared without regard to case.
fn installed_copy() -> bool {
    let Some(program_files) = program_files() else {
        return false;
    };
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    is_installed_image(&exe, &program_files)
}

/// Whether `exe` is the installed image under `program_files` (pure, but for the resolving of the
/// two paths, which a missing file fails and so answers no).
pub(crate) fn is_installed_image(exe: &Path, program_files: &Path) -> bool {
    let installed = program_files.join("CrossFX").join("crossfx.exe");
    let resolve = |path: &Path| std::fs::canonicalize(path).ok();
    match (resolve(exe), resolve(&installed)) {
        (Some(exe), Some(installed)) => same_path(&exe, &installed),
        _ => false,
    }
}

/// Two resolved paths name one file: Windows' file names compare without regard to case.
pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// The Program Files folder of this process's view, by the known-folder API.
#[allow(unsafe_code)]
fn program_files() -> Option<PathBuf> {
    // SAFETY: a known folder id and no token; the string returned is ours to free, which is done
    // below once it is copied.
    let path: PWSTR =
        unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None) }.ok()?;
    // SAFETY: a NUL-terminated wide string the call allocated.
    let text = unsafe { path.to_string() }.ok();
    // SAFETY: allocated by the shell with the COM allocator, freed once.
    unsafe { CoTaskMemFree(Some(path.0.cast_const().cast())) };
    text.map(PathBuf::from)
}

/// Whether Windows Installer has the original FxSound installed, by the helper's rule
/// ([`fxvad::product_query`]): every product of its UpgradeCode this process can see, each asked
/// in the machine context; only a per-machine registration — what FxSound's own installer makes —
/// counts, a per-user one alone does not, and a query that failed counts as installed (fail
/// closed). So the engine and `crossfx-driver-setup` never disagree about one machine (wave 2 fix
/// round 2, r3).
#[allow(unsafe_code)]
fn original_installed() -> bool {
    const MAX_PRODUCTS: u32 = 64;
    let code = wide(fxvad::FXSOUND_UPGRADE_CODE);
    let mut related = Vec::new();
    let mut enumeration_error = None;
    for index in 0..MAX_PRODUCTS {
        // A product code: 38 characters and the terminator.
        let mut product = [0_u16; 39];
        // SAFETY: `code` is a NUL-terminated wide string; `product` holds the 39 characters the
        // call writes at most.
        let result = unsafe {
            MsiEnumRelatedProductsW(
                PCWSTR(code.as_ptr()),
                None,
                index,
                PWSTR(product.as_mut_ptr()),
            )
        };
        if result == ERROR_NO_MORE_ITEMS.0 {
            break;
        }
        if result != ERROR_SUCCESS.0 {
            enumeration_error = Some(result);
            break;
        }
        let mut state = [0_u16; 8];
        let mut length = u32::try_from(state.len()).unwrap_or(0);
        // SAFETY: `product` is the NUL-terminated code the call above wrote; no user SID in the
        // machine context; `state` holds `length` characters.
        let answer = unsafe {
            MsiGetProductInfoExW(
                PCWSTR(product.as_ptr()),
                PCWSTR::null(),
                MSIINSTALLCONTEXT_MACHINE,
                INSTALLPROPERTY_PRODUCTSTATE,
                Some(PWSTR(state.as_mut_ptr())),
                Some(&raw mut length),
            )
        };
        related.push(fxvad::MachineRegistration::from_answer(answer));
    }
    fxvad::product_query(enumeration_error, &related).installed()
}

/// Whether the machine is ARM64, whatever this process is emulated as.
#[allow(unsafe_code)]
fn arm64() -> bool {
    let mut process = IMAGE_FILE_MACHINE(0);
    let mut native = IMAGE_FILE_MACHINE(0);
    // SAFETY: the pseudo-handle of this process; both outputs are locals.
    let read =
        unsafe { IsWow64Process2(GetCurrentProcess(), &raw mut process, Some(&raw mut native)) };
    read.is_ok() && native == IMAGE_FILE_MACHINE_ARM64
}

/// When the running Windows booted, a UTC FILETIME: now less the time since the boot.
#[allow(unsafe_code)]
fn boot_time() -> Option<u64> {
    // SAFETY: neither call takes anything.
    let now = unsafe { GetSystemTimeAsFileTime() };
    // SAFETY: as above.
    let up_ms = unsafe { GetTickCount64() };
    let now = (u64::from(now.dwHighDateTime) << 32) | u64::from(now.dwLowDateTime);
    now.checked_sub(up_ms.checked_mul(10_000)?)
}

/// Read the install's facts.
pub(crate) fn read() -> InstallFacts {
    let record = fxvad::Record::from_values(|name| value(fxvad::RECORD_KEY, name));
    let install = |name: &str| value(fxvad::INSTALL_KEY, name);
    let number = |name: &str| match install(name) {
        Some(RegValue::Dword(n)) => Some(u64::from(n)),
        Some(RegValue::Qword(n)) => Some(n),
        _ => None,
    };
    let edition = match install(fxvad::EDITION) {
        Some(RegValue::Sz(text)) => Edition::of(installed_copy(), Some(&text)),
        _ => Edition::Zip,
    };
    InstallFacts {
        record,
        edition,
        bundled: number(fxvad::FXVAD_BUNDLED) == Some(1),
        outcome: number(fxvad::FXVAD_OUTCOME).and_then(|n| u32::try_from(n).ok()),
        outcome_time: number(fxvad::FXVAD_OUTCOME_TIME),
        declined: number(fxvad::FXVAD_DECLINED) == Some(1),
        boot: boot_time(),
        original_installed: original_installed(),
        arm64: arm64(),
    }
}

/// How long ago the user last touched the keyboard or the mouse, in this session.
pub(crate) fn idle() -> Option<Duration> {
    let mut last = LASTINPUTINFO {
        cbSize: u32::try_from(size_of::<LASTINPUTINFO>()).ok()?,
        dwTime: 0,
    };
    // SAFETY: `last` is of the size it says, and outlives the call.
    let known = unsafe { GetLastInputInfo(&raw mut last) }.as_bool();
    // SAFETY: no arguments. Both count on through a sleep and wrap together.
    let now = unsafe { GetTickCount() };
    known.then(|| Duration::from_millis(now.wrapping_sub(last.dwTime).into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_values_decode_as_the_record_reads_them() {
        assert_eq!(
            decode(REG_DWORD, &30_u32.to_le_bytes()),
            Some(RegValue::Dword(30))
        );
        assert_eq!(
            decode(REG_QWORD, &133_u64.to_le_bytes()),
            Some(RegValue::Qword(133))
        );
        let sz: Vec<u8> = "setup\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode(REG_SZ, &sz), Some(RegValue::Sz("setup".to_owned())));
        let multi: Vec<u8> = "console=a\0multimedia=\0\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(
            decode(REG_MULTI_SZ, &multi),
            Some(RegValue::MultiSz(vec![
                "console=a".to_owned(),
                "multimedia=".to_owned()
            ]))
        );
        assert_eq!(decode(REG_DWORD, &[1, 0]), None, "too short");
        assert_eq!(decode(REG_VALUE_TYPE(3), &[1, 2, 3]), None, "REG_BINARY");
    }

    /// T-U22's "running from elsewhere": the edition is trusted only for the installed image.
    #[test]
    fn only_the_installed_image_is_the_installed_copy() {
        let root = std::env::temp_dir().join(format!("crossfx-install-{}", std::process::id()));
        let installed = root.join("Program Files").join("CrossFX");
        let elsewhere = root.join("Downloads").join("CrossFX");
        std::fs::create_dir_all(&installed).expect("a folder");
        std::fs::create_dir_all(&elsewhere).expect("a folder");
        std::fs::write(installed.join("crossfx.exe"), b"").expect("a file");
        std::fs::write(elsewhere.join("crossfx.exe"), b"").expect("a file");
        let program_files = root.join("Program Files");
        assert!(is_installed_image(
            &installed.join("crossfx.exe"),
            &program_files
        ));
        assert!(is_installed_image(
            &root
                .join("PROGRAM FILES")
                .join("crossfx")
                .join("CROSSFX.EXE"),
            &program_files
        ));
        assert!(!is_installed_image(
            &elsewhere.join("crossfx.exe"),
            &program_files
        ));
        assert!(!is_installed_image(
            &installed.join("missing.exe"),
            &program_files
        ));
        let _ = std::fs::remove_dir_all(&root);
    }
}
