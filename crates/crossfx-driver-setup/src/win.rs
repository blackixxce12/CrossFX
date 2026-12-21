//! The real system calls behind [`Os`] and [`RecordStore`] (driver design rev 2 §3.2.1–§3.2.5).
//!
//! **Never called by a test.** Every rule above this module is tested through `crate::fake`; this
//! module is compiled with the rest and runs only in the helper itself, which the installers start
//! (and CI's legs T-C4/T-C5, later waves). Written from Microsoft's documentation of each function
//! only (rev 2 §3.2.1). What it calls, by verb:
//!
//! - **read only** (`plan`, and the facts of every verb): Windows Installer's UpgradeCode query, the
//!   process list, `IsWow64Process2`, SetupAPI's device list of every class (present or not) and the
//!   devnodes' properties, the in-memory element of `ROOT\FXVAD` whose compatible-driver list names
//!   the staged packages (never registered), the MMDevice API's render endpoints, the service
//!   manager's status of the two audio services, three registry values of the platform, CrossFX's
//!   own record; for the first defaults (D28, `crate::win_defaults`) the default render endpoint of
//!   each role, the session's signed-in user and the token's user;
//! - **changes** (`install`, `remove`, `forget`, `rollback`, after E0's preconditions):
//!   `SetupCopyOEMInfW` (`SP_COPY_NOOVERWRITE`), `SetupDiCreateDeviceInfoW` (`DICD_GENERATE_ID`),
//!   `SPDRP_HARDWAREID` and `DIF_REGISTERDEVICE`, `SetupDiSetDevicePropertyW` (CrossFX's tag only),
//!   `DiInstallDevice` (flags 0), `DiRollbackDriver`, `DiUninstallDevice` (flags 0),
//!   `SetupUninstallOEMInfW` (flags 0), CrossFX's record and `FxvadOutcome`; and, after E5 of a
//!   first installation only, `IPolicyConfig::SetDefaultEndpoint` for each role Windows moved to
//!   the new endpoint (D28).

#![allow(unsafe_code)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossfx_core::fxvad::{
    self, DeviceFacts, DriverDate, DriverVer, DriverVersion, RegValue, TagData, TagValue,
};
use crossfx_hardening::Refusal;
use crossfx_hardening::journal::{self, JournalError, JournalStore, ProtectedKey};
use crossfx_hardening::lock::{self, Held, LockName};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_DEVNODE_STATUS_FLAGS, CM_Get_DevNode_Status, CM_Get_Device_IDW, CM_Get_Parent,
    CM_LOCATE_DEVNODE_PHANTOM, CM_Locate_DevNodeW, CM_PROB, CMP_WaitNoPendingInstallEvents,
    CR_SUCCESS, DI_ENUMSINGLEINF, DICD_GENERATE_ID, DIF_REGISTERDEVICE, DIGCF_ALLCLASSES,
    DIINSTALLDEVICE_FLAGS, DN_HAS_PROBLEM, DN_STARTED, DiInstallDevice, DiRollbackDriver,
    DiUninstallDevice, GUID_DEVCLASS_MEDIA, HDEVINFO, ROLLBACK_FLAG_NO_UI, SP_COPY_NOOVERWRITE,
    SP_DEVINFO_DATA, SP_DEVINSTALL_PARAMS_W, SP_DRVINFO_DATA_V2_W, SP_DRVINFO_DETAIL_DATA_W,
    SPDIT_COMPATDRIVER, SPDRP_HARDWAREID, SPOST_PATH, SetupCopyOEMInfW, SetupDiBuildDriverInfoList,
    SetupDiCallClassInstaller, SetupDiCreateDeviceInfoList, SetupDiCreateDeviceInfoW,
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiEnumDriverInfoW,
    SetupDiGetClassDevsW, SetupDiGetDeviceInstallParamsW, SetupDiGetDeviceInstanceIdW,
    SetupDiGetDevicePropertyW, SetupDiGetDriverInfoDetailW, SetupDiGetINFClassW,
    SetupDiOpenDeviceInfoW, SetupDiSetDeviceInstallParamsW, SetupDiSetDevicePropertyW,
    SetupDiSetDeviceRegistryPropertyW, SetupGetInfDriverStoreLocationW, SetupSetNonInteractiveMode,
    SetupUninstallOEMInfW,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_CompatibleIds, DEVPKEY_Device_DriverDate, DEVPKEY_Device_DriverInfPath,
    DEVPKEY_Device_DriverProvider, DEVPKEY_Device_DriverVersion, DEVPKEY_Device_FirstInstallDate,
    DEVPKEY_Device_HardwareIds, DEVPKEY_Device_InstallDate, DEVPKEY_Device_Service,
    DEVPROP_TYPE_FILETIME, DEVPROP_TYPE_STRING, DEVPROP_TYPE_STRING_LIST, DEVPROP_TYPE_UINT32,
    DEVPROPTYPE,
};
use windows::Win32::Foundation::{
    CloseHandle, DEVPROPKEY, ERROR_ACCESS_DENIED, ERROR_FILE_EXISTS, ERROR_FILE_NOT_FOUND,
    ERROR_NO_MORE_ITEMS, ERROR_NOT_FOUND, ERROR_SUCCESS, FILETIME, HWND, WIN32_ERROR,
};
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, DEVICE_STATE_DISABLED, DEVICE_STATEMASK_ALL, IMMDeviceEnumerator,
    MMDeviceEnumerator, eRender,
};
use windows::Win32::System::ApplicationInstallationAndServicing::{
    INSTALLPROPERTY_PRODUCTSTATE, MSIINSTALLCONTEXT_MACHINE, MsiEnumRelatedProductsW,
    MsiGetProductInfoExW,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateGuid, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, REG_DWORD, REG_MULTI_SZ, REG_QWORD, REG_SZ, REG_VALUE_TYPE, RRF_NOEXPAND,
    RRF_RT_ANY, RRF_SUBKEY_WOW6464KEY, RegGetValueW,
};
use windows::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS,
};
use windows::Win32::System::SystemInformation::{
    GetSystemTimeAsFileTime, GetWindowsDirectoryW, IMAGE_FILE_MACHINE, IMAGE_FILE_MACHINE_AMD64,
    IMAGE_FILE_MACHINE_ARM64,
};
use windows::Win32::System::Threading::{GetCurrentProcess, IsWow64Process2, TerminateProcess};
use windows_core::{BOOL, GUID, PCWSTR, PWSTR};

use crate::facts::{
    Arch, BoundDriver, DevnodeInfo, MachineRegistration, Platform, ProductQuery, StagedPackage,
    TagState,
};
use crate::os::{DriverChoice, Os, OsError, RebootNeeded, RecordStore, SessionUser, Staged};

/// The file name the place check holds the image to.
pub const IMAGE_NAME: &str = "crossfx-driver-setup.exe";

/// `text` as a NUL-terminated wide string.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// `text` as a `REG_MULTI_SZ`-style list of one string: the hardware id property.
fn multi_sz(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0, 0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// The text of a NUL-terminated buffer.
fn text_of(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&u| u == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

/// A Win32 error out of a `windows_core::Error`.
fn code_of(error: &windows_core::Error) -> u32 {
    error.code().0.cast_unsigned() & 0xFFFF
}

fn os_error(call: &'static str, error: &windows_core::Error) -> OsError {
    OsError::new(call, code_of(error))
}

fn filetime(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

/// Now, as a UTC FILETIME.
#[must_use]
pub fn now() -> u64 {
    // SAFETY: no arguments.
    filetime(unsafe { GetSystemTimeAsFileTime() })
}

/// `SetupSetNonInteractiveMode(TRUE)`: SetupAPI fails instead of showing UI.
pub fn non_interactive() {
    // SAFETY: a flag.
    let _ = unsafe { SetupSetNonInteractiveMode(true) };
}

/// This process's place verdict (r2): recorded by the main thread — by [`decide_place`] before a
/// watchdog is armed and again where a change begins — and only read by the watchdog.
static PLACE: crossfx_hardening::place::Verdict = crossfx_hardening::place::Verdict::new();

/// The place check, run once on the main thread and kept: before the watchdog is armed (so the
/// watchdog never has to run it), and where the outcome is written. Returns whether it passed.
pub fn decide_place() -> bool {
    if let Some(passed) = PLACE.known() {
        return passed;
    }
    let passed = crossfx_hardening::place::check_place(IMAGE_NAME).is_ok();
    PLACE.record(passed);
    passed
}

/// `FxvadOutcome` and `FxvadOutcomeTime` written now: the watchdog's last act. It only reads the
/// kept place verdict — it never runs the place check, which loads shell code and opens files and
/// could block on a lock the stuck main thread holds (r2) — and writes nothing unless the verdict
/// is a pass.
pub fn write_outcome_now(code: u32) {
    if PLACE.passed() {
        let _ = write_outcome_values(code, now());
    }
}

/// One line on standard output without the standard library's stdout lock: the watchdog's
/// message, written while the main thread may be stuck anywhere. Lost if it cannot be written.
pub fn emergency_line(text: &str) {
    use std::io::Write as _;
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _};
    let handle = std::io::stdout().as_raw_handle();
    if handle.is_null() {
        return;
    }
    // SAFETY: the process's own standard output handle, only borrowed: `ManuallyDrop` never
    // closes it.
    let mut file = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_handle(handle) });
    let _ = file.write_all(format!("{text}\r\n").as_bytes());
}

/// End this process at once with `code`: `TerminateProcess` on itself, which runs no DLL's
/// `DLL_PROCESS_DETACH` and takes no loader lock — unlike `ExitProcess` (`std::process::exit`),
/// which could block for ever on the very call the watchdog guards (a co-installer stuck holding
/// the loader lock or a SetupAPI critical section).
pub fn terminate_now(code: u32) -> ! {
    // SAFETY: the pseudo-handle of this process; the call does not return when it succeeds.
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), code) };
    std::process::abort()
}

fn write_outcome(code: u32, time: u64) -> Result<(), OsError> {
    // Only the installed image writes the outcome: a copy elsewhere changes nothing (pb3).
    if !decide_place() {
        return Err(OsError::new("the place check", 0));
    }
    write_outcome_values(code, time)
}

/// The two values themselves, once the place is known to be right.
fn write_outcome_values(code: u32, time: u64) -> Result<(), OsError> {
    let map = |e: JournalError| match e {
        JournalError::Os { call, code } => OsError::new(call, code),
        _ => OsError::new("FxvadOutcome", 0),
    };
    journal::set_machine_value(
        fxvad::INSTALL_KEY,
        fxvad::FXVAD_OUTCOME,
        &RegValue::Dword(code),
    )
    .map_err(map)?;
    journal::set_machine_value(
        fxvad::INSTALL_KEY,
        fxvad::FXVAD_OUTCOME_TIME,
        &RegValue::Qword(time),
    )
    .map_err(map)
}

/// The thread's COM apartment (the multithreaded one), left when dropped.
pub struct Apartment(bool);

impl Apartment {
    /// Enter it.
    #[must_use]
    pub fn enter() -> Self {
        // SAFETY: no reserved pointer; paired with `CoUninitialize` in `Drop` when it succeeded.
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: paired with the successful `CoInitializeEx` above.
            unsafe { CoUninitialize() };
        }
    }
}

// ---- registry reads (read only) -------------------------------------------------------------------

/// `HKLM\<path>` `name`, 64-bit view, read only; `None` when absent or unreadable.
fn read_value(path: &str, name: &str) -> Result<Option<RegValue>, u32> {
    let subkey = wide(path);
    let value = wide(name);
    let flags = RRF_RT_ANY | RRF_SUBKEY_WOW6464KEY | RRF_NOEXPAND;
    let mut kind = REG_VALUE_TYPE::default();
    let mut size = 0_u32;
    // SAFETY: a size query; the strings outlive the call.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            flags,
            Some(&raw mut kind),
            None,
            Some(&raw mut size),
        )
    };
    if result == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if result != ERROR_SUCCESS {
        return Err(result.0);
    }
    let mut buffer = vec![0_u8; size as usize + 4];
    let mut size = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
    // SAFETY: `buffer` holds `size` bytes.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            flags,
            Some(&raw mut kind),
            Some(buffer.as_mut_ptr().cast()),
            Some(&raw mut size),
        )
    };
    if result == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if result != ERROR_SUCCESS {
        return Err(result.0);
    }
    buffer.truncate(size as usize);
    Ok(decode(kind, &buffer))
}

fn decode(kind: REG_VALUE_TYPE, bytes: &[u8]) -> Option<RegValue> {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    match kind {
        REG_DWORD => Some(RegValue::Dword(u32::from_le_bytes(
            bytes.get(..4)?.try_into().ok()?,
        ))),
        REG_QWORD => Some(RegValue::Qword(u64::from_le_bytes(
            bytes.get(..8)?.try_into().ok()?,
        ))),
        REG_SZ => Some(RegValue::Sz(text_of(&units))),
        REG_MULTI_SZ => Some(RegValue::MultiSz(
            units
                .split(|&u| u == 0)
                .take_while(|line| !line.is_empty())
                .map(String::from_utf16_lossy)
                .collect(),
        )),
        _ => None,
    }
}

fn read_dword(path: &str, name: &str) -> Option<u32> {
    match read_value(path, name) {
        Ok(Some(RegValue::Dword(v))) => Some(v),
        _ => None,
    }
}

// ---- the record ------------------------------------------------------------------------------------

/// CrossFX's record `HKLM\SOFTWARE\CrossFX\Fxvad`: read unelevated through the registry's read-only
/// calls (Users may read it), written through the hardening crate's protected key, opened at the
/// first write (which needs the elevation E0 checked).
#[derive(Debug, Default)]
pub struct RecordKey {
    key: Option<ProtectedKey>,
}

impl RecordKey {
    /// The record, not opened yet.
    #[must_use]
    pub const fn new() -> Self {
        Self { key: None }
    }

    fn writable(&mut self) -> Result<&mut ProtectedKey, JournalError> {
        if self.key.is_none() {
            self.key = Some(ProtectedKey::open(
                fxvad::RECORD_KEY,
                journal::RECORD_ACCESS,
            )?);
        }
        self.key.as_mut().ok_or(JournalError::Os {
            call: "open",
            code: 0,
        })
    }
}

impl JournalStore for RecordKey {
    fn read(&self, name: &str) -> Result<Option<RegValue>, JournalError> {
        match &self.key {
            Some(key) => key.read(name),
            None => read_value(fxvad::RECORD_KEY, name).map_err(|code| JournalError::Os {
                call: "RegGetValueW",
                code,
            }),
        }
    }

    fn write(&mut self, name: &str, value: &RegValue) -> Result<(), JournalError> {
        self.writable()?.write(name, value)
    }

    fn delete(&mut self, name: &str) -> Result<(), JournalError> {
        if self.key.is_none()
            && read_value(fxvad::RECORD_KEY, fxvad::value::RECORD_VERSION) == Ok(None)
        {
            return Ok(());
        }
        self.writable()?.delete(name)
    }

    fn flush(&mut self) -> Result<(), JournalError> {
        match &mut self.key {
            Some(key) => key.flush(),
            None => Ok(()),
        }
    }
}

impl RecordStore for RecordKey {
    fn remove_key(&mut self) -> Result<(), JournalError> {
        self.key = None;
        ProtectedKey::delete_key(fxvad::RECORD_KEY)
    }
}

// ---- device information sets -------------------------------------------------------------------------

/// A device information set, destroyed when dropped.
struct DevInfo(HDEVINFO);

impl Drop for DevInfo {
    fn drop(&mut self) {
        // SAFETY: a set this module created, destroyed once.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

fn devinfo_data() -> SP_DEVINFO_DATA {
    SP_DEVINFO_DATA {
        cbSize: u32::try_from(size_of::<SP_DEVINFO_DATA>()).unwrap_or(0),
        ..SP_DEVINFO_DATA::default()
    }
}

/// A set holding the one devnode `instance` (present or not).
fn open_one(instance: &str) -> Result<(DevInfo, SP_DEVINFO_DATA), OsError> {
    // SAFETY: no class, no window.
    let set = DevInfo(
        unsafe { SetupDiCreateDeviceInfoList(None, None) }
            .map_err(|e| os_error("SetupDiCreateDeviceInfoList", &e))?,
    );
    let mut data = devinfo_data();
    let id = wide(instance);
    // SAFETY: our set; `id` outlives the call; `data` is a local with its size set.
    unsafe { SetupDiOpenDeviceInfoW(set.0, PCWSTR(id.as_ptr()), None, 0, Some(&raw mut data)) }
        .map_err(|e| os_error("SetupDiOpenDeviceInfoW", &e))?;
    Ok((set, data))
}

/// A device property: its type and bytes; `Err(code)` with the Win32 error when unread.
fn property(
    set: &DevInfo,
    data: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
) -> Result<(DEVPROPTYPE, Vec<u8>), u32> {
    let mut kind = DEVPROPTYPE::default();
    let mut size = 0_u32;
    // SAFETY: a size query on our set.
    let first = unsafe {
        SetupDiGetDevicePropertyW(
            set.0,
            data,
            key,
            &raw mut kind,
            None,
            Some(&raw mut size),
            0,
        )
    };
    if let Err(error) = &first {
        let code = code_of(error);
        if code != 122 {
            // Anything but ERROR_INSUFFICIENT_BUFFER.
            return Err(code);
        }
    }
    let mut buffer = vec![0_u8; size as usize];
    // SAFETY: `buffer` holds `size` bytes.
    unsafe {
        SetupDiGetDevicePropertyW(
            set.0,
            data,
            key,
            &raw mut kind,
            Some(&mut buffer),
            Some(&raw mut size),
            0,
        )
    }
    .map_err(|e| code_of(&e))?;
    buffer.truncate(size as usize);
    Ok((kind, buffer))
}

fn units(bytes: &[u8]) -> Vec<u16> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect()
}

fn prop_string(set: &DevInfo, data: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<String> {
    match property(set, data, key) {
        Ok((kind, bytes)) if kind == DEVPROP_TYPE_STRING => {
            Some(text_of(&units(&bytes))).filter(|t| !t.is_empty())
        }
        _ => None,
    }
}

fn prop_list(set: &DevInfo, data: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Vec<String> {
    match property(set, data, key) {
        Ok((kind, bytes)) if kind == DEVPROP_TYPE_STRING_LIST => units(&bytes)
            .split(|&u| u == 0)
            .take_while(|line| !line.is_empty())
            .map(String::from_utf16_lossy)
            .collect(),
        _ => Vec::new(),
    }
}

fn prop_filetime(set: &DevInfo, data: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<u64> {
    match property(set, data, key) {
        Ok((kind, bytes)) if kind == DEVPROP_TYPE_FILETIME => {
            Some(u64::from_le_bytes(bytes.get(..8)?.try_into().ok()?))
        }
        _ => None,
    }
}

fn tag_key(pid: u32) -> DEVPROPKEY {
    let c = fxvad::TAG_CATEGORY;
    DEVPROPKEY {
        fmtid: GUID::from_values(c.data1, c.data2, c.data3, c.data4),
        pid,
    }
}

/// CrossFX's tag on a devnode.
fn tag(set: &DevInfo, data: &SP_DEVINFO_DATA) -> TagState {
    let mut denied = false;
    let mut found = Vec::new();
    for pid in 2..=10 {
        match property(set, data, &tag_key(pid)) {
            Ok((kind, bytes)) => {
                let value = if kind == DEVPROP_TYPE_STRING {
                    Some(TagValue::Text(text_of(&units(&bytes))))
                } else if kind == DEVPROP_TYPE_STRING_LIST {
                    Some(TagValue::List(
                        units(&bytes)
                            .split(|&u| u == 0)
                            .take_while(|l| !l.is_empty())
                            .map(String::from_utf16_lossy)
                            .collect(),
                    ))
                } else if kind == DEVPROP_TYPE_FILETIME {
                    bytes
                        .get(..8)
                        .and_then(|b| b.try_into().ok())
                        .map(|b| TagValue::FileTime(u64::from_le_bytes(b)))
                } else if kind == DEVPROP_TYPE_UINT32 {
                    bytes
                        .get(..4)
                        .and_then(|b| b.try_into().ok())
                        .map(|b| TagValue::U32(u32::from_le_bytes(b)))
                } else {
                    None
                };
                if let Some(value) = value {
                    found.push((pid, value));
                }
            }
            Err(code) if code == ERROR_ACCESS_DENIED.0 => denied = true,
            Err(_) => {}
        }
    }
    if denied && found.is_empty() {
        return TagState::Unreadable;
    }
    TagData::from_properties(|pid| {
        found
            .iter()
            .find(|(p, _)| *p == pid)
            .map(|(_, v)| v.clone())
    })
    .map_or(TagState::Absent, TagState::Read)
}

/// The published INF's original name: the file name of its driver store copy.
fn original_name(published: &str) -> Option<String> {
    store_location(published).and_then(|path| {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
    })
}

/// `SetupGetInfDriverStoreLocationW`: the INF's copy in the driver store.
fn store_location(published: &str) -> Option<PathBuf> {
    let name = wide(published);
    let mut buffer = [0_u16; 1024];
    // SAFETY: `name` outlives the call; `buffer` is a local the call writes into.
    unsafe {
        SetupGetInfDriverStoreLocationW(
            PCWSTR(name.as_ptr()),
            None,
            PCWSTR::null(),
            &mut buffer,
            None,
        )
    }
    .ok()?;
    Some(PathBuf::from(text_of(&buffer))).filter(|p| !p.as_os_str().is_empty())
}

/// A render endpoint and its parent devnode.
#[derive(Debug, Clone)]
struct RenderEndpoint {
    id: Option<String>,
    parent: Option<String>,
    state: u32,
}

/// Every render endpoint, in any state, with its parent devnode's instance id.
fn render_endpoints() -> Vec<RenderEndpoint> {
    let mut out = Vec::new();
    // SAFETY: no aggregation; the thread is in the apartment `main_entry` entered.
    let Ok(enumerator): windows_core::Result<IMMDeviceEnumerator> =
        (unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) })
    else {
        return out;
    };
    // SAFETY: the enumerator is alive.
    let Ok(collection) = (unsafe {
        enumerator.EnumAudioEndpoints(
            eRender,
            windows::Win32::Media::Audio::DEVICE_STATE(DEVICE_STATEMASK_ALL),
        )
    }) else {
        return out;
    };
    // SAFETY: the collection is alive.
    let count = unsafe { collection.GetCount() }.unwrap_or(0);
    for index in 0..count {
        // SAFETY: an index below the count.
        let Ok(device) = (unsafe { collection.Item(index) }) else {
            continue;
        };
        // SAFETY: the device is alive; the id is ours to free, freed once after the read.
        let id = unsafe {
            device.GetId().ok().map(|id| {
                let text = id.to_string().unwrap_or_default();
                CoTaskMemFree(Some(id.as_ptr().cast_const().cast()));
                text
            })
        };
        // SAFETY: the device is alive.
        let state = unsafe { device.GetState() }.map_or(0, |s| s.0);
        out.push(RenderEndpoint {
            parent: id.as_deref().and_then(endpoint_parent),
            id,
            state,
        });
    }
    out
}

/// The parent devnode of endpoint `id`'s software device `SWD\MMDEVAPI\<id>`.
fn endpoint_parent(id: &str) -> Option<String> {
    let instance = wide(&format!(r"SWD\MMDEVAPI\{id}"));
    let mut devinst = 0_u32;
    // SAFETY: `instance` outlives the call; `devinst` is a local.
    let located = unsafe {
        CM_Locate_DevNodeW(
            &raw mut devinst,
            PCWSTR(instance.as_ptr()),
            CM_LOCATE_DEVNODE_PHANTOM,
        )
    };
    if located != CR_SUCCESS {
        return None;
    }
    let mut parent = 0_u32;
    // SAFETY: locals.
    if unsafe { CM_Get_Parent(&raw mut parent, devinst, 0) } != CR_SUCCESS {
        return None;
    }
    let mut buffer = [0_u16; 201];
    // SAFETY: a local buffer the call writes at most its length into.
    if unsafe { CM_Get_Device_IDW(parent, &mut buffer, 0) } != CR_SUCCESS {
        return None;
    }
    Some(text_of(&buffer))
}

/// The devnode in `set` at `data`, if it is one of FxSound LLC's.
fn read_devnode(
    set: &DevInfo,
    data: &SP_DEVINFO_DATA,
    endpoints: &[RenderEndpoint],
) -> Option<DevnodeInfo> {
    let mut id = [0_u16; 201];
    // SAFETY: our set and element; `id` is a local buffer.
    unsafe { SetupDiGetDeviceInstanceIdW(set.0, data, Some(&mut id), None) }.ok()?;
    let instance_id = text_of(&id);
    let service = prop_string(set, data, &DEVPKEY_Device_Service);
    let hardware_ids = prop_list(set, data, &DEVPKEY_Device_HardwareIds);
    let compatible_ids = prop_list(set, data, &DEVPKEY_Device_CompatibleIds);
    let classification = fxvad::classify(&DeviceFacts {
        service: service.as_deref(),
        hardware_ids: &hardware_ids,
        compatible_ids: &compatible_ids,
        friendly_name: "",
        adapter_name: "",
        // A devnode is decided by its service and ids alone: names never.
        on_hardware_bus: true,
    })?;
    let mut status = CM_DEVNODE_STATUS_FLAGS::default();
    let mut problem = CM_PROB::default();
    // SAFETY: locals; a devnode that is not present fails.
    let present =
        unsafe { CM_Get_DevNode_Status(&raw mut status, &raw mut problem, data.DevInst, 0) }
            == CR_SUCCESS;
    let started = present && status.0 & DN_STARTED.0 != 0;
    let problem = (present && status.0 & DN_HAS_PROBLEM.0 != 0).then_some(problem.0);
    let driver = prop_string(set, data, &DEVPKEY_Device_DriverInfPath).map(|inf_path| {
        let date = prop_filetime(set, data, &DEVPKEY_Device_DriverDate)
            .and_then(DriverDate::from_filetime);
        let version = prop_string(set, data, &DEVPKEY_Device_DriverVersion)
            .and_then(|v| DriverVersion::parse(&v));
        BoundDriver {
            original_name: original_name(&inf_path),
            provider: prop_string(set, data, &DEVPKEY_Device_DriverProvider),
            ver: date
                .zip(version)
                .map(|(date, version)| DriverVer { date, version }),
            inf_path,
        }
    });
    let own: Vec<&RenderEndpoint> = endpoints
        .iter()
        .filter(|e| {
            e.parent
                .as_deref()
                .is_some_and(|p| p.eq_ignore_ascii_case(&instance_id))
        })
        .collect();
    let active = own.iter().any(|e| e.state == DEVICE_STATE_ACTIVE.0);
    let disabled = own.iter().any(|e| e.state == DEVICE_STATE_DISABLED.0);
    Some(DevnodeInfo {
        kind: classification.kind,
        service,
        hardware_ids,
        present,
        started,
        problem,
        driver,
        install_date: prop_filetime(set, data, &DEVPKEY_Device_InstallDate),
        first_install_date: prop_filetime(set, data, &DEVPKEY_Device_FirstInstallDate),
        tag: tag(set, data),
        endpoint_disabled: disabled && !active,
        render_endpoint: !own.is_empty(),
        instance_id,
    })
}

/// The SHA-256 of a file; `None` when absent.
fn sha256_of(path: &Path) -> Result<Option<String>, OsError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(crate::sha256::hex(&bytes))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(OsError::new(
            "ReadFile",
            error.raw_os_error().map_or(0, i32::cast_unsigned),
        )),
    }
}

/// A published INF's name, `oem<digits>.inf`: the only form `%windir%\INF\` is joined with.
fn is_published_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower
        .strip_prefix("oem")
        .and_then(|rest| rest.strip_suffix(".inf"))
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

fn windows_dir() -> Option<PathBuf> {
    let mut buffer = [0_u16; 512];
    // SAFETY: a local buffer.
    let length = unsafe { GetWindowsDirectoryW(Some(&mut buffer)) } as usize;
    (length > 0 && length < buffer.len()).then(|| PathBuf::from(text_of(&buffer)))
}

fn service_running(manager: windows::Win32::System::Services::SC_HANDLE, name: &str) -> bool {
    let name = wide(name);
    // SAFETY: our manager handle; `name` outlives the call.
    let Ok(service) =
        (unsafe { OpenServiceW(manager, PCWSTR(name.as_ptr()), SERVICE_QUERY_STATUS) })
    else {
        return false;
    };
    let mut status = SERVICE_STATUS::default();
    // SAFETY: our service handle; `status` is a local.
    let read = unsafe { QueryServiceStatus(service, &raw mut status) };
    // SAFETY: closed once.
    let _ = unsafe { CloseServiceHandle(service) };
    read.is_ok() && status.dwCurrentState == SERVICE_RUNNING
}

// ---- the system ----------------------------------------------------------------------------------------

/// The element E2 creates, kept between `create_element` and `register_element`.
struct Element {
    set: DevInfo,
    data: SP_DEVINFO_DATA,
}

/// The real system.
pub struct WindowsOs {
    element: Option<Element>,
    lock: Option<Held<lock::Namespace, lock::Mutex>>,
}

impl WindowsOs {
    /// The system, nothing held.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            element: None,
            lock: None,
        }
    }
}

impl Default for WindowsOs {
    fn default() -> Self {
        Self::new()
    }
}

impl Os for WindowsOs {
    fn fxsound_product(&mut self) -> ProductQuery {
        // Every product of the UpgradeCode this process can see (per machine, and the calling
        // user's per-user ones), each then asked in the machine context: only a per-machine
        // registration — what FxSound's own installer makes — counts (pb4).
        const MAX_PRODUCTS: u32 = 64;
        let code = wide(fxvad::FXSOUND_UPGRADE_CODE);
        let mut related = Vec::new();
        let mut enumeration_error = None;
        for index in 0..MAX_PRODUCTS {
            let mut product = [0_u16; 39];
            // SAFETY: `code` is NUL-terminated; `product` holds the 39 characters the call writes.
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
            // SAFETY: `product` is the NUL-terminated code the call above wrote; no user SID in
            // the machine context; `state` holds `length` characters.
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
            // A per-user registration is reported as `PerUserOnly` in the facts (plan and its JSON),
            // never printed here: `plan --json`'s output is JSON alone.
            related.push(MachineRegistration::from_answer(answer));
        }
        crate::facts::product_query(enumeration_error, &related)
    }

    fn fxsound_process(&mut self) -> bool {
        // SAFETY: a snapshot of the process list, closed below.
        let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
            // Fail closed: an unreadable process list counts as FxSound running.
            return true;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(0),
            ..PROCESSENTRY32W::default()
        };
        let mut found = false;
        // SAFETY: our snapshot; `entry` has its size set.
        let mut more = unsafe { Process32FirstW(snapshot, &raw mut entry) }.is_ok();
        while more {
            if text_of(&entry.szExeFile).eq_ignore_ascii_case("FxSound.exe") {
                found = true;
                break;
            }
            // SAFETY: as above.
            more = unsafe { Process32NextW(snapshot, &raw mut entry) }.is_ok();
        }
        // SAFETY: closed once.
        let _ = unsafe { CloseHandle(snapshot) };
        found
    }

    fn crossfx_unattended(&mut self) -> bool {
        // SAFETY: a snapshot of the process list, closed below.
        let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
            // Fail closed: an unreadable process list counts as CrossFX running.
            return true;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(0),
            ..PROCESSENTRY32W::default()
        };
        let mut sessions = Vec::new();
        // SAFETY: our snapshot; `entry` has its size set.
        let mut more = unsafe { Process32FirstW(snapshot, &raw mut entry) }.is_ok();
        while more {
            if text_of(&entry.szExeFile).eq_ignore_ascii_case("crossfx.exe") {
                sessions.push(crate::win_defaults::session_of_process(entry.th32ProcessID));
            }
            // SAFETY: as above.
            more = unsafe { Process32NextW(snapshot, &raw mut entry) }.is_ok();
        }
        // SAFETY: closed once.
        let _ = unsafe { CloseHandle(snapshot) };
        if sessions.is_empty() {
            return false;
        }
        // The sessions are read only once there is a CrossFX to place in one; a list that cannot
        // be read leaves every other session unknown, which counts as unattended.
        let states = crate::win_defaults::session_states();
        crate::facts::crossfx_in_an_unattended_session(
            crate::win_defaults::own_session(),
            sessions,
            |id| {
                states
                    .as_ref()?
                    .iter()
                    .find(|(session, _)| *session == id)
                    .map(|(_, active)| *active)
            },
        )
    }

    fn native_arch(&mut self) -> Arch {
        let mut process = IMAGE_FILE_MACHINE(0);
        let mut native = IMAGE_FILE_MACHINE(0);
        // SAFETY: the pseudo-handle of this process; locals.
        if unsafe { IsWow64Process2(GetCurrentProcess(), &raw mut process, Some(&raw mut native)) }
            .is_err()
        {
            return Arch::Other;
        }
        match native {
            IMAGE_FILE_MACHINE_AMD64 => Arch::X64,
            IMAGE_FILE_MACHINE_ARM64 => Arch::Arm64,
            _ => Arch::Other,
        }
    }

    fn platform(&mut self) -> Platform {
        let workstation = match read_value(
            r"SYSTEM\CurrentControlSet\Control\ProductOptions",
            "ProductType",
        ) {
            Ok(Some(RegValue::Sz(kind))) => Some(kind.eq_ignore_ascii_case("WinNT")),
            _ => None,
        };
        // SAFETY: the local machine's manager, connect only; closed below.
        let audio_services =
            unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }
                .ok()
                .map(|manager| {
                    let running = service_running(manager, "Audiosrv")
                        && service_running(manager, "AudioEndpointBuilder");
                    // SAFETY: closed once.
                    let _ = unsafe { CloseServiceHandle(manager) };
                    running
                });
        Platform {
            workstation,
            audio_services,
            secure_boot: read_dword(
                r"SYSTEM\CurrentControlSet\Control\SecureBoot\State",
                "UEFISecureBootEnabled",
            ),
            smart_app_control: read_dword(
                r"SYSTEM\CurrentControlSet\Control\CI\Policy",
                "VerifiedAndReputablePolicyState",
            ),
        }
    }

    fn devnodes(&mut self) -> Result<Vec<DevnodeInfo>, OsError> {
        let endpoints = render_endpoints();
        // SAFETY: every class, present or not (no DIGCF_PRESENT), no window.
        let set = DevInfo(
            unsafe { SetupDiGetClassDevsW(None, PCWSTR::null(), None, DIGCF_ALLCLASSES) }
                .map_err(|e| os_error("SetupDiGetClassDevsW", &e))?,
        );
        let mut out = Vec::new();
        for index in 0.. {
            let mut data = devinfo_data();
            // SAFETY: our set; `data` has its size set.
            if unsafe { SetupDiEnumDeviceInfo(set.0, index, &raw mut data) }.is_err() {
                break;
            }
            if let Some(devnode) = read_devnode(&set, &data, &endpoints) {
                out.push(devnode);
            }
        }
        Ok(out)
    }

    fn staged_packages(&mut self) -> Result<Vec<StagedPackage>, OsError> {
        // SAFETY: the Media class; no window.
        let set = DevInfo(
            unsafe { SetupDiCreateDeviceInfoList(Some(&GUID_DEVCLASS_MEDIA), None) }
                .map_err(|e| os_error("SetupDiCreateDeviceInfoList", &e))?,
        );
        let mut data = devinfo_data();
        let name = wide("MEDIA");
        // SAFETY: our set; an in-memory element only, never registered.
        unsafe {
            SetupDiCreateDeviceInfoW(
                set.0,
                PCWSTR(name.as_ptr()),
                &GUID_DEVCLASS_MEDIA,
                PCWSTR::null(),
                None,
                DICD_GENERATE_ID,
                Some(&raw mut data),
            )
        }
        .map_err(|e| os_error("SetupDiCreateDeviceInfoW", &e))?;
        let hwid = multi_sz(fxvad::HARDWARE_ID);
        // SAFETY: our element; `hwid` outlives the call.
        unsafe {
            SetupDiSetDeviceRegistryPropertyW(set.0, &raw mut data, SPDRP_HARDWAREID, Some(&hwid))
        }
        .map_err(|e| os_error("SetupDiSetDeviceRegistryPropertyW", &e))?;
        // SAFETY: our element.
        unsafe { SetupDiBuildDriverInfoList(set.0, Some(&raw mut data), SPDIT_COMPATDRIVER) }
            .map_err(|e| os_error("SetupDiBuildDriverInfoList", &e))?;
        let mut out = Vec::new();
        for index in 0.. {
            let mut driver = SP_DRVINFO_DATA_V2_W {
                cbSize: u32::try_from(size_of::<SP_DRVINFO_DATA_V2_W>()).unwrap_or(0),
                ..SP_DRVINFO_DATA_V2_W::default()
            };
            // SAFETY: our set and element; `driver` has its size set.
            if unsafe {
                SetupDiEnumDriverInfoW(
                    set.0,
                    Some(&raw const data),
                    SPDIT_COMPATDRIVER,
                    index,
                    &raw mut driver,
                )
            }
            .is_err()
            {
                break;
            }
            let Some(inf) = driver_inf(&set, &data, &driver) else {
                continue;
            };
            let published = Path::new(&inf)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let version = driver.DriverVersion;
            let parts = [
                (version >> 48) as u16,
                (version >> 32) as u16,
                (version >> 16) as u16,
                version as u16,
            ];
            out.push(StagedPackage {
                original_name: original_name(&published),
                provider: Some(text_of(&driver.ProviderName)).filter(|p| !p.is_empty()),
                ver: DriverDate::from_filetime(filetime(driver.DriverDate)).map(|date| DriverVer {
                    date,
                    version: DriverVersion(parts),
                }),
                published_name: published,
            });
        }
        Ok(out)
    }

    fn devnode(&mut self, instance: &str) -> Result<Option<DevnodeInfo>, OsError> {
        let Ok((set, data)) = open_one(instance) else {
            return Ok(None);
        };
        Ok(read_devnode(&set, &data, &render_endpoints()))
    }

    fn file_sha256(&mut self, path: &Path) -> Result<Option<String>, OsError> {
        sha256_of(path)
    }

    fn published_inf_sha256(&mut self, published: &str) -> Result<Option<String>, OsError> {
        if !is_published_name(published) {
            return Ok(None);
        }
        let dir = windows_dir().ok_or(OsError::new("GetWindowsDirectoryW", 0))?;
        sha256_of(&dir.join("INF").join(published))
    }

    fn store_catalog_sha256(&mut self, published: &str) -> Result<Option<String>, OsError> {
        if !is_published_name(published) {
            return Ok(None);
        }
        let Some(inf) = store_location(published) else {
            return Ok(None);
        };
        let Some(cat) = crate::package::Pins::default().file("cat", crate::facts::HELPER_ARCH)
        else {
            return Ok(None);
        };
        let name = cat.install_as.rsplit('/').next().unwrap_or("");
        match inf.parent() {
            Some(folder) => sha256_of(&folder.join(name)),
            None => Ok(None),
        }
    }

    fn now(&mut self) -> u64 {
        now()
    }

    fn new_record_id(&mut self) -> String {
        // SAFETY: no arguments.
        let guid = unsafe { CoCreateGuid() }.unwrap_or_default();
        format!("{{{guid:?}}}")
    }

    fn default_render(&mut self, role: fxvad::Role) -> Result<Option<String>, OsError> {
        crate::win_defaults::default_render(role)
    }

    fn endpoint_active(&mut self, id: &str) -> bool {
        render_endpoints().iter().any(|e| {
            e.state == DEVICE_STATE_ACTIVE.0
                && e.id.as_deref().is_some_and(|i| i.eq_ignore_ascii_case(id))
        })
    }

    fn endpoint_of(&mut self, instance: &str) -> Option<String> {
        let mut endpoints: Vec<RenderEndpoint> = render_endpoints()
            .into_iter()
            .filter(|e| {
                e.parent
                    .as_deref()
                    .is_some_and(|p| p.eq_ignore_ascii_case(instance))
            })
            .collect();
        endpoints.sort_by_key(|e| e.state != DEVICE_STATE_ACTIVE.0);
        endpoints.into_iter().find_map(|e| e.id)
    }

    fn settle_defaults(&mut self, quiet: Duration, bound: Duration) -> bool {
        crate::win_defaults::settle(quiet, bound)
    }

    fn session_user(&mut self) -> SessionUser {
        crate::win_defaults::session_user()
    }

    fn token_user(&mut self) -> Option<String> {
        crate::win_defaults::token_user()
    }

    fn begin_change(&mut self, remaining: Duration) -> Result<PathBuf, Refusal> {
        crossfx_hardening::elevation::require_elevated()?;
        let image = crossfx_hardening::place::check_place(IMAGE_NAME);
        PLACE.record(image.is_ok());
        let image = image?;
        if self.lock.is_none() {
            let held = lock::acquire_for_run(LockName::FxvadTransaction, remaining)?;
            if held.was_abandoned() {
                println!("the previous run ended without releasing its lock; its record decides");
            }
            self.lock = Some(held);
        }
        Ok(image)
    }

    fn stage(&mut self, inf: &Path) -> Result<Staged, OsError> {
        let source = wide(&inf.to_string_lossy());
        let mut name = [0_u16; 260];
        // SAFETY: `source` outlives the call; `name` is a local buffer.
        let result = unsafe {
            SetupCopyOEMInfW(
                PCWSTR(source.as_ptr()),
                PCWSTR::null(),
                SPOST_PATH,
                SP_COPY_NOOVERWRITE,
                Some(&mut name),
                None,
                None,
            )
        };
        let full = text_of(&name);
        let published = Path::new(&full)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match result {
            Ok(()) => Ok(Staged {
                published_name: published,
                added: true,
            }),
            Err(error) if code_of(&error) == ERROR_FILE_EXISTS.0 && !published.is_empty() => {
                Ok(Staged {
                    published_name: published,
                    added: false,
                })
            }
            Err(error) => Err(os_error("SetupCopyOEMInfW", &error)),
        }
    }

    fn create_element(&mut self, inf: Option<&Path>) -> Result<String, OsError> {
        let mut class = GUID_DEVCLASS_MEDIA;
        let mut class_name = [0_u16; 64];
        if let Some(inf) = inf {
            let path = wide(&inf.to_string_lossy());
            // SAFETY: `path` outlives the call; the outputs are locals.
            unsafe {
                SetupDiGetINFClassW(PCWSTR(path.as_ptr()), &raw mut class, &mut class_name, None)
            }
            .map_err(|e| os_error("SetupDiGetINFClassW", &e))?;
        } else {
            class_name[..5].copy_from_slice(&wide("MEDIA")[..5]);
        }
        // SAFETY: the INF's class; no window.
        let set = DevInfo(
            unsafe { SetupDiCreateDeviceInfoList(Some(&raw const class), None) }
                .map_err(|e| os_error("SetupDiCreateDeviceInfoList", &e))?,
        );
        let mut data = devinfo_data();
        // SAFETY: our set; the class name is NUL-terminated in its buffer.
        unsafe {
            SetupDiCreateDeviceInfoW(
                set.0,
                PCWSTR(class_name.as_ptr()),
                &raw const class,
                PCWSTR::null(),
                None,
                DICD_GENERATE_ID,
                Some(&raw mut data),
            )
        }
        .map_err(|e| os_error("SetupDiCreateDeviceInfoW", &e))?;
        let mut id = [0_u16; 201];
        // SAFETY: our element; a local buffer.
        unsafe { SetupDiGetDeviceInstanceIdW(set.0, &raw const data, Some(&mut id), None) }
            .map_err(|e| os_error("SetupDiGetDeviceInstanceIdW", &e))?;
        self.element = Some(Element { set, data });
        Ok(text_of(&id))
    }

    fn register_element(&mut self) -> Result<(), OsError> {
        let Some(element) = &mut self.element else {
            return Err(OsError::new("DIF_REGISTERDEVICE", 0));
        };
        let hwid = multi_sz(fxvad::HARDWARE_ID);
        // SAFETY: our element; `hwid` outlives the call.
        unsafe {
            SetupDiSetDeviceRegistryPropertyW(
                element.set.0,
                &raw mut element.data,
                SPDRP_HARDWAREID,
                Some(&hwid),
            )
        }
        .map_err(|e| os_error("SetupDiSetDeviceRegistryPropertyW", &e))?;
        // SAFETY: our element.
        unsafe {
            SetupDiCallClassInstaller(
                DIF_REGISTERDEVICE,
                element.set.0,
                Some(&raw const element.data),
            )
        }
        .map_err(|e| os_error("SetupDiCallClassInstaller(DIF_REGISTERDEVICE)", &e))
    }

    fn discard_element(&mut self) {
        self.element = None;
    }

    fn write_tag(&mut self, instance: &str, properties: &[(u32, TagValue)]) -> Result<(), OsError> {
        let (set, data) = open_one(instance)?;
        for (pid, value) in properties {
            let (kind, bytes): (DEVPROPTYPE, Vec<u8>) = match value {
                TagValue::Text(text) => (
                    DEVPROP_TYPE_STRING,
                    wide(text).iter().flat_map(|u| u.to_le_bytes()).collect(),
                ),
                TagValue::List(list) => {
                    let mut bytes: Vec<u8> = list
                        .iter()
                        .flat_map(|line| wide(line))
                        .flat_map(u16::to_le_bytes)
                        .collect();
                    bytes.extend_from_slice(&[0, 0]);
                    (DEVPROP_TYPE_STRING_LIST, bytes)
                }
                TagValue::FileTime(time) => (DEVPROP_TYPE_FILETIME, time.to_le_bytes().to_vec()),
                TagValue::U32(n) => (DEVPROP_TYPE_UINT32, n.to_le_bytes().to_vec()),
            };
            // SAFETY: our set and element; `bytes` outlives the call.
            unsafe {
                SetupDiSetDevicePropertyW(
                    set.0,
                    &raw const data,
                    &tag_key(*pid),
                    kind,
                    Some(&bytes),
                    0,
                )
            }
            .map_err(|e| os_error("SetupDiSetDevicePropertyW", &e))?;
        }
        Ok(())
    }

    fn install_driver(
        &mut self,
        instance: &str,
        driver: &DriverChoice,
    ) -> Result<RebootNeeded, OsError> {
        let (set, mut data) = open_one(instance)?;
        let mut reboot = BOOL(0);
        match driver {
            DriverChoice::BestInStore => {
                // SAFETY: our set and element; `reboot` is a local.
                unsafe {
                    DiInstallDevice(
                        None,
                        set.0,
                        &raw const data,
                        None,
                        DIINSTALLDEVICE_FLAGS(0),
                        Some(&raw mut reboot),
                    )
                }
                .map_err(|e| os_error("DiInstallDevice", &e))?;
            }
            DriverChoice::Bundled(inf) => {
                let mut params = SP_DEVINSTALL_PARAMS_W {
                    cbSize: u32::try_from(size_of::<SP_DEVINSTALL_PARAMS_W>()).unwrap_or(0),
                    ..SP_DEVINSTALL_PARAMS_W::default()
                };
                // SAFETY: our set and element; `params` has its size set.
                unsafe {
                    SetupDiGetDeviceInstallParamsW(set.0, Some(&raw const data), &raw mut params)
                }
                .map_err(|e| os_error("SetupDiGetDeviceInstallParamsW", &e))?;
                let path = wide(&inf.to_string_lossy());
                if path.len() > params.DriverPath.len() {
                    return Err(OsError::new("DriverPath", 206));
                }
                params.DriverPath[..path.len()].copy_from_slice(&path);
                params.Flags |= DI_ENUMSINGLEINF;
                // SAFETY: as above.
                unsafe {
                    SetupDiSetDeviceInstallParamsW(set.0, Some(&raw const data), &raw const params)
                }
                .map_err(|e| os_error("SetupDiSetDeviceInstallParamsW", &e))?;
                // SAFETY: our element.
                unsafe {
                    SetupDiBuildDriverInfoList(set.0, Some(&raw mut data), SPDIT_COMPATDRIVER)
                }
                .map_err(|e| os_error("SetupDiBuildDriverInfoList", &e))?;
                let mut node = SP_DRVINFO_DATA_V2_W {
                    cbSize: u32::try_from(size_of::<SP_DRVINFO_DATA_V2_W>()).unwrap_or(0),
                    ..SP_DRVINFO_DATA_V2_W::default()
                };
                // SAFETY: our set and element; `node` has its size set.
                unsafe {
                    SetupDiEnumDriverInfoW(
                        set.0,
                        Some(&raw const data),
                        SPDIT_COMPATDRIVER,
                        0,
                        &raw mut node,
                    )
                }
                .map_err(|e| os_error("SetupDiEnumDriverInfoW", &e))?;
                // SAFETY: our set, element and driver node; `reboot` is a local.
                unsafe {
                    DiInstallDevice(
                        None,
                        set.0,
                        &raw const data,
                        Some(&raw const node),
                        DIINSTALLDEVICE_FLAGS(0),
                        Some(&raw mut reboot),
                    )
                }
                .map_err(|e| os_error("DiInstallDevice", &e))?;
            }
        }
        Ok(reboot.as_bool())
    }

    fn wait_pnp_idle(&mut self, timeout: Duration) -> bool {
        let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: a timeout.
        unsafe { CMP_WaitNoPendingInstallEvents(ms) == 0 }
    }

    fn wait_render_endpoint(&mut self, instance: &str, timeout: Duration) -> bool {
        let start = Instant::now();
        loop {
            if render_endpoints().iter().any(|e| {
                e.parent
                    .as_deref()
                    .is_some_and(|p| p.eq_ignore_ascii_case(instance))
            }) {
                return true;
            }
            if start.elapsed() >= timeout {
                return false;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    fn uninstall_device(&mut self, instance: &str) -> Result<RebootNeeded, OsError> {
        let (set, data) = open_one(instance)?;
        let mut reboot = BOOL(0);
        // SAFETY: our set and element; flags 0; `reboot` is a local.
        unsafe {
            DiUninstallDevice(
                HWND::default(),
                set.0,
                &raw const data,
                0,
                Some(&raw mut reboot),
            )
        }
        .map_err(|e| os_error("DiUninstallDevice", &e))?;
        Ok(reboot.as_bool())
    }

    fn rollback_driver(&mut self, instance: &str) -> Result<RebootNeeded, OsError> {
        let (set, data) = open_one(instance)?;
        let mut reboot = BOOL(0);
        // SAFETY: our set and element; `reboot` is a local.
        unsafe {
            DiRollbackDriver(
                set.0,
                &raw const data,
                None,
                ROLLBACK_FLAG_NO_UI,
                Some(&raw mut reboot),
            )
        }
        .map_err(|e| os_error("DiRollbackDriver", &e))?;
        Ok(reboot.as_bool())
    }

    fn uninstall_package(&mut self, published: &str) -> Result<(), OsError> {
        if !is_published_name(published) {
            return Err(OsError::new("SetupUninstallOEMInfW", ERROR_NOT_FOUND.0));
        }
        let name = wide(published);
        // SAFETY: `name` outlives the call; flags 0: refused while a device uses it.
        let removed = unsafe { SetupUninstallOEMInfW(PCWSTR(name.as_ptr()), 0, None) };
        if removed.as_bool() {
            Ok(())
        } else {
            let error = windows_core::Error::from_thread();
            Err(os_error("SetupUninstallOEMInfW", &error))
        }
    }

    fn set_default_render(&mut self, id: &str, role: fxvad::Role) -> Result<(), OsError> {
        crate::win_defaults::set_default_render(id, role)
    }

    fn write_outcome(&mut self, code: u32, time: u64) -> Result<(), OsError> {
        write_outcome(code, time)
    }

    fn fx_vad_declined(&mut self) -> bool {
        read_dword(fxvad::INSTALL_KEY, fxvad::FXVAD_DECLINED) == Some(1)
    }

    fn set_fx_vad_declined(&mut self, declined: bool) -> Result<(), OsError> {
        // The marker is an HKLM write: only between `begin_change`'s checks and the drop that
        // releases them (elevation, the installed image, the single-run lock). `lock` is Some
        // only after `begin_change` passed all three, so without it nothing is written.
        if self.lock.is_none() {
            return Err(OsError::new("FxvadDeclined: no change guard", 0));
        }
        let value = RegValue::Dword(u32::from(declined));
        journal::set_machine_value(fxvad::INSTALL_KEY, fxvad::FXVAD_DECLINED, &value).map_err(
            |e| match e {
                JournalError::Os { call, code } => OsError::new(call, code),
                _ => OsError::new("FxvadDeclined", 0),
            },
        )?;
        // The caller contracts on the value having taken: read it back through the ordinary
        // unelevated view, not the write's own success.
        if read_dword(fxvad::INSTALL_KEY, fxvad::FXVAD_DECLINED) == Some(u32::from(declined)) {
            Ok(())
        } else {
            Err(OsError::new("FxvadDeclined read-back", 0))
        }
    }
}

/// The INF file of a driver node.
fn driver_inf(
    set: &DevInfo,
    data: &SP_DEVINFO_DATA,
    driver: &SP_DRVINFO_DATA_V2_W,
) -> Option<String> {
    // A buffer of whole `u64`s, so that the detail structure is aligned.
    let mut buffer = vec![0_u64; 1024];
    let size = u32::try_from(buffer.len() * 8).unwrap_or(0);
    let detail = buffer.as_mut_ptr().cast::<SP_DRVINFO_DETAIL_DATA_W>();
    // SAFETY: `detail` points at a zeroed, aligned buffer of `size` bytes, larger than the fixed
    // part of the structure, whose `cbSize` is set to that fixed part as the documentation asks.
    unsafe {
        (*detail).cbSize = u32::try_from(size_of::<SP_DRVINFO_DETAIL_DATA_W>()).unwrap_or(0);
        SetupDiGetDriverInfoDetailW(set.0, Some(data), driver, Some(detail), size, None).ok()?;
        Some(text_of(&(*detail).InfFileName)).filter(|t| !t.is_empty())
    }
}

#[allow(dead_code)]
const fn _unused(_: WIN32_ERROR) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_published_inf_names_are_joined_with_the_inf_folder() {
        for good in ["oem0.inf", "OEM42.INF", "oem123.inf"] {
            assert!(is_published_name(good), "{good}");
        }
        for bad in [
            "",
            "oem.inf",
            "oem1.inf.bak",
            "..\\oem1.inf",
            "oem1x.inf",
            "fxvad.inf",
            "oem-1.inf",
        ] {
            assert!(!is_published_name(bad), "{bad}");
        }
    }

    #[test]
    fn registry_buffers_decode_as_the_record_reads_them() {
        let sz: Vec<u8> = "abc\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(decode(REG_SZ, &sz), Some(RegValue::Sz("abc".into())));
        let multi: Vec<u8> = "a\0bc\0\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(
            decode(REG_MULTI_SZ, &multi),
            Some(RegValue::MultiSz(vec!["a".into(), "bc".into()]))
        );
        assert_eq!(
            decode(REG_DWORD, &7_u32.to_le_bytes()),
            Some(RegValue::Dword(7))
        );
        assert_eq!(
            decode(REG_QWORD, &9_u64.to_le_bytes()),
            Some(RegValue::Qword(9))
        );
        assert_eq!(decode(REG_DWORD, &[1, 2]), None);
    }

    #[test]
    fn the_hardware_id_property_is_a_doubly_terminated_list() {
        let bytes = multi_sz(fxvad::HARDWARE_ID);
        let units = units(&bytes);
        assert_eq!(units.len(), fxvad::HARDWARE_ID.len() + 2);
        assert_eq!(&units[units.len() - 2..], &[0, 0]);
    }

    #[test]
    fn a_declined_marker_write_without_the_change_guard_is_refused() {
        // A fresh WindowsOs holds no single-run lock: begin_change is the only way to get one,
        // after its elevation and place checks. Both directions are refused before any registry
        // access (nothing is written by this test).
        let mut os = WindowsOs::new();
        assert!(
            <WindowsOs as Os>::set_fx_vad_declined(&mut os, false).is_err(),
            "clearing without the guard must be refused"
        );
        assert!(
            <WindowsOs as Os>::set_fx_vad_declined(&mut os, true).is_err(),
            "setting without the guard must be refused"
        );
    }

    #[test]
    fn the_tag_category_is_the_core_guid() {
        let key = tag_key(9);
        assert_eq!(
            format!("{{{:?}}}", key.fmtid).to_lowercase(),
            fxvad::TAG_CATEGORY.to_string()
        );
        assert_eq!(key.pid, 9);
    }
}
