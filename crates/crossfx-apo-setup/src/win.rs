//! The real Windows calls behind [`crate::os::Os`] (APO design rev 4 R4-D41; review corrections).
//!
//! **The system calls are never called by a test** (as `crate::win` in the driver helper): every
//! rule is tested on `crate::fake::FakeOs`; this runs only in the installed, elevated helper. The
//! pure session observation helper ([`sessions_can_observe`]) is unit-tested below.

#![allow(unsafe_code)]

use std::collections::BTreeMap;
use std::io::Read as _;
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crossfx_core::apo::{
    APO_CONTEXT_GUID, APO_DLL_NAME, APO_JOURNAL_KEY, APO_SETUP_EXE, APO_STATE_KEY,
};
use crossfx_core::fxvad::{self, RegValue};
use crossfx_core::identity::BINARY;
use crossfx_hardening::Refusal;
use crossfx_hardening::journal::{self, JournalError, JournalStore, ProtectedKey};
use crossfx_hardening::lock::{
    self, Created, Held, LockName, LockOs, Namespace, Wait, WindowsLocks,
};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_DEVNODE_STATUS_FLAGS, CM_Get_DevNode_Status, CM_Get_Parent, CM_LOCATE_DEVNODE_PHANTOM,
    CM_Locate_DevNodeW, CM_PROB, CR_SUCCESS,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_CompatibleIds, DEVPKEY_Device_EnumeratorName, DEVPKEY_Device_HardwareIds,
    DEVPKEY_Device_Service, DEVPROP_TYPE_STRING, DEVPROP_TYPE_STRING_LIST, DEVPROPTYPE,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS,
    ERROR_NOT_FOUND, ERROR_SUCCESS, FILETIME, GetLastError, HANDLE, HLOCAL, LocalFree,
    WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, DEVICE_STATE, DEVICE_STATE_ACTIVE, IAudioSessionManager2, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator,
};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, DACL_SECURITY_INFORMATION, LookupAccountNameW, LookupPrivilegeValueW,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_BACKUP_NAME,
    SE_PRIVILEGE_ENABLED, SE_RESTORE_NAME, SECURITY_ATTRIBUTES, SID_NAME_USE,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, HKEY_USERS, KEY_CREATE_SUB_KEY, KEY_ENUMERATE_SUB_KEYS,
    KEY_QUERY_VALUE, KEY_SET_VALUE, KEY_WOW64_64KEY, KEY_WRITE, REG_BINARY,
    REG_CREATE_KEY_DISPOSITION, REG_CREATED_NEW_KEY, REG_DWORD, REG_MULTI_SZ,
    REG_OPTION_BACKUP_RESTORE, REG_OPTION_NON_VOLATILE, REG_QWORD, REG_SAM_FLAGS, REG_SZ,
    REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteKeyExW, RegDeleteValueW, RegEnumKeyExW,
    RegFlushKey, RegGetKeySecurity, RegOpenKeyExW, RegQueryValueExW, RegSetKeySecurity,
    RegSetValueExW,
};
use windows::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTS_CURRENT_SERVER_HANDLE, WTS_INFO_CLASS, WTSDomainName, WTSFreeMemory,
    WTSGetActiveConsoleSessionId, WTSQuerySessionInformationW, WTSUserName,
};
use windows::Win32::System::Services::{
    CloseServiceHandle, ControlService, ENUM_SERVICE_STATUSW, EnumDependentServicesW,
    OpenSCManagerW, OpenServiceW, QueryServiceStatus, QueryServiceStatusEx, SC_HANDLE,
    SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO, SERVICE_ACTIVE, SERVICE_CONTROL_STOP,
    SERVICE_ENUMERATE_DEPENDENTS, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START,
    SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_PROCESS, SERVICE_STOP,
    SERVICE_STOP_PENDING, SERVICE_STOPPED, StartServiceW,
};
use windows::Win32::System::SystemInformation::{
    GetSystemDirectoryW, GetSystemTimeAsFileTime, GetTickCount64, IMAGE_FILE_MACHINE,
    IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64,
};
use windows::Win32::System::TaskScheduler::{
    IRegisteredTask, ITaskFolder, ITaskService, TASK_CREATE_OR_UPDATE, TASK_LOGON_SERVICE_ACCOUNT,
    TaskScheduler,
};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetCurrentProcessId, IsWow64Process2, OpenProcessToken,
    ReleaseMutex, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::System::Variant::{VARIANT, VARIANT_0_0, VARIANT_0_0_0, VT_BSTR, VariantClear};
use windows_core::{BOOL, PCWSTR, PWSTR};

use crate::decide::{
    self, CLSID, PKEY_COMBINED_BLUETOOTH, PKEY_DISABLE_SYSFX_KEY, PKEY_EFFECT_PACK_ENABLED,
    PKEY_EFFECT_PACK_NAME,
};
use crate::os::{
    AudiosrvStatus, COM_AUDIO_ENGINE_VALUE_NAMES, ComState, ContextResult, DllFinalize, DllStatus,
    EndpointSnapshot, EngineState, FxList, FxValue, HostFacts, JOURNAL_SCHEMA, Journal,
    JournalRead, NativeArch, OUTCOME_NOTHING, Os, OsError, RegData, desired_com_state,
};
use crate::settings::{self, Flow, RawValue, Record, RecordRead, SettingKey};

const CURRENT_VERSION_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
const SAC_KEY: &str = r"SYSTEM\CurrentControlSet\Control\CI\Policy";
const RENDER_ROOT: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render";
const CLSID_ROOT: &str = r"SOFTWARE\Classes\CLSID";
const AUDIO_ENGINE_ROOT: &str = r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects";
const MODE_KEY_SUFFIX: &str = r"Software\CrossFX\Mode";
const JOURNAL_VALUE: &str = "JournalJson";
const APO_LOCK_OBJECT: &str = "Apo.Setup";
const PKEY_DEVICE_FRIENDLY_NAME: &str = "{a45c254e-df1c-4efd-8020-67d146a850e0},14";
const PKEY_DEVICE_DESC: &str = "{a45c254e-df1c-4efd-8020-67d146a850e0},2";
const PKEY_DEVICE_INTERFACE_FRIENDLY_NAME: &str = "{b3f8fa53-0004-438e-9003-51a46e139bfc},6";
const FINALIZE_TASK_NAME: &str = "CrossFXApoFinalize";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtDeleteKey(key_handle: HKEY) -> i32;
}

// -------------------------------------------------------------------------------------------------
// Small helpers
// -------------------------------------------------------------------------------------------------

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn code_of(error: &windows_core::Error) -> u32 {
    error.code().0.cast_unsigned() & 0xFFFF
}

fn os_error(call: &'static str, error: &windows_core::Error) -> OsError {
    OsError::new(call, code_of(error))
}

fn filetime_parts(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

fn now_filetime() -> u64 {
    filetime_parts(unsafe { GetSystemTimeAsFileTime() })
}

fn journal_error(call: &'static str, error: JournalError) -> OsError {
    match error {
        JournalError::Os { call: inner, code } => OsError::new(inner, code),
        _ => OsError::new(call, 0),
    }
}

fn text_from_units(units: &[u16]) -> Option<String> {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16(&units[..end]).ok()
}

fn decode_sz(bytes: &[u8]) -> Option<String> {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    text_from_units(&units)
}

fn decode_multi_sz(bytes: &[u8]) -> Option<Vec<String>> {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let mut out = Vec::new();
    for part in units.split(|&u| u == 0) {
        if part.is_empty() {
            if out.is_empty() {
                continue;
            }
            break;
        }
        out.push(String::from_utf16(part).ok()?);
    }
    Some(out)
}

fn encode_sz(text: &str) -> Vec<u8> {
    wide(text).into_iter().flat_map(u16::to_le_bytes).collect()
}

fn encode_multi(values: &[String]) -> Vec<u8> {
    let mut units: Vec<u16> = Vec::new();
    if values.is_empty() {
        units.push(0);
    } else {
        for value in values {
            units.extend(value.encode_utf16());
            units.push(0);
        }
    }
    units.push(0);
    units.into_iter().flat_map(u16::to_le_bytes).collect()
}

fn decode_reg_data(kind: u32, bytes: &[u8]) -> RegData {
    match kind {
        k if k == REG_DWORD.0 => bytes.get(..4).and_then(|b| b.try_into().ok()).map_or_else(
            || RegData::Raw {
                kind,
                bytes: bytes.to_vec(),
            },
            |b| RegData::Dword(u32::from_le_bytes(b)),
        ),
        k if k == REG_QWORD.0 => bytes.get(..8).and_then(|b| b.try_into().ok()).map_or_else(
            || RegData::Raw {
                kind,
                bytes: bytes.to_vec(),
            },
            |b| RegData::Qword(u64::from_le_bytes(b)),
        ),
        k if k == REG_SZ.0 => decode_sz(bytes).map_or_else(
            || RegData::Raw {
                kind,
                bytes: bytes.to_vec(),
            },
            RegData::Sz,
        ),
        k if k == REG_MULTI_SZ.0 => decode_multi_sz(bytes).map_or_else(
            || RegData::Raw {
                kind,
                bytes: bytes.to_vec(),
            },
            RegData::MultiSz,
        ),
        _ => RegData::Raw {
            kind,
            bytes: bytes.to_vec(),
        },
    }
}

fn reg_data_bytes(value: &RegData) -> (REG_VALUE_TYPE, Vec<u8>) {
    match value {
        RegData::Dword(v) => (REG_DWORD, v.to_le_bytes().to_vec()),
        RegData::Qword(v) => (REG_QWORD, v.to_le_bytes().to_vec()),
        RegData::Sz(s) => (REG_SZ, encode_sz(s)),
        RegData::MultiSz(list) => (REG_MULTI_SZ, encode_multi(list)),
        RegData::Raw { kind, bytes } => (REG_VALUE_TYPE(*kind), bytes.clone()),
    }
}

// -------------------------------------------------------------------------------------------------
// Registry primitives
// -------------------------------------------------------------------------------------------------

fn reg_open(root: HKEY, subkey: &str, access: REG_SAM_FLAGS) -> Result<Option<HKEY>, u32> {
    let key = wide(subkey);
    let mut handle = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR(key.as_ptr()),
            None,
            access | KEY_WOW64_64KEY,
            &raw mut handle,
        )
    };
    if status == ERROR_SUCCESS {
        Ok(Some(handle))
    } else if status == ERROR_FILE_NOT_FOUND {
        Ok(None)
    } else {
        Err(status.0)
    }
}

fn reg_create(root: HKEY, subkey: &str, access: REG_SAM_FLAGS) -> Result<(HKEY, bool), u32> {
    let key = wide(subkey);
    let mut handle = HKEY::default();
    let mut disposition = REG_CREATE_KEY_DISPOSITION::default();
    let status = unsafe {
        RegCreateKeyExW(
            root,
            PCWSTR(key.as_ptr()),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            access | KEY_WOW64_64KEY,
            None,
            &raw mut handle,
            Some(&raw mut disposition),
        )
    };
    if status == ERROR_SUCCESS {
        Ok((handle, disposition == REG_CREATED_NEW_KEY))
    } else {
        Err(status.0)
    }
}

fn query_value_handle(handle: HKEY, name: &str) -> Result<Option<(u32, Vec<u8>)>, u32> {
    let value = wide(name);
    let mut kind = REG_VALUE_TYPE::default();
    let mut size = 0_u32;
    let status = unsafe {
        RegQueryValueExW(
            handle,
            PCWSTR(value.as_ptr()),
            None,
            Some(&raw mut kind),
            None,
            Some(&raw mut size),
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_SUCCESS && status != ERROR_MORE_DATA {
        return Err(status.0);
    }
    let mut bytes = vec![0_u8; size as usize];
    if size == 0 {
        // A zero-length value: the second query returns ERROR_SUCCESS with no bytes.
        let status = unsafe {
            RegQueryValueExW(
                handle,
                PCWSTR(value.as_ptr()),
                None,
                Some(&raw mut kind),
                None,
                Some(&raw mut size),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(status.0);
        }
        return Ok(Some((kind.0, bytes)));
    }
    let mut size2 = size;
    let status = unsafe {
        RegQueryValueExW(
            handle,
            PCWSTR(value.as_ptr()),
            None,
            Some(&raw mut kind),
            Some(bytes.as_mut_ptr()),
            Some(&raw mut size2),
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_SUCCESS {
        return Err(status.0);
    }
    bytes.truncate(size2 as usize);
    Ok(Some((kind.0, bytes)))
}

fn reg_get_raw_on(root: HKEY, subkey: &str, name: &str) -> Result<Option<(u32, Vec<u8>)>, u32> {
    let Some(handle) = reg_open(root, subkey, KEY_QUERY_VALUE)? else {
        return Ok(None);
    };
    let result = query_value_handle(handle, name);
    unsafe {
        let _ = RegCloseKey(handle);
    }
    result
}

fn reg_get_raw(root: HKEY, subkey: &str, name: &str) -> Option<(u32, Vec<u8>)> {
    reg_get_raw_on(root, subkey, name).ok().flatten()
}

fn reg_value_present(root: HKEY, subkey: &str, name: &str) -> Result<bool, u32> {
    Ok(reg_get_raw_on(root, subkey, name)?.is_some())
}

fn reg_key_exists(root: HKEY, subkey: &str) -> Result<bool, u32> {
    let Some(handle) = reg_open(root, subkey, KEY_QUERY_VALUE)? else {
        return Ok(false);
    };
    unsafe {
        let _ = RegCloseKey(handle);
    }
    Ok(true)
}

/// Whether an endpoint's Context key is there, from the attempt to open it. Its DACL names the
/// console user it was made for: another account that is not elevated is refused the key, which a
/// missing one never does (`ERROR_FILE_NOT_FOUND`). The read-only verbs run that way
/// (`offer`, `plan`), and one such key must not hide every device from them.
fn context_present(opened: Result<bool, u32>) -> Result<bool, u32> {
    match opened {
        Err(code) if code == ERROR_ACCESS_DENIED.0 => Ok(true),
        other => other,
    }
}

fn reg_enum_subkeys(root: HKEY, subkey: &str) -> Result<Vec<String>, u32> {
    let Some(handle) = reg_open(root, subkey, KEY_ENUMERATE_SUB_KEYS)? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    let mut index = 0_u32;
    loop {
        let mut buffer = [0_u16; 256];
        let mut length = buffer.len() as u32;
        let status = unsafe {
            RegEnumKeyExW(
                handle,
                index,
                Some(PWSTR(buffer.as_mut_ptr())),
                &raw mut length,
                None,
                None,
                None,
                None,
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status != ERROR_SUCCESS {
            unsafe {
                let _ = RegCloseKey(handle);
            }
            return Err(status.0);
        }
        out.push(String::from_utf16_lossy(&buffer[..length as usize]));
        index += 1;
    }
    unsafe {
        let _ = RegCloseKey(handle);
    }
    Ok(out)
}

fn reg_set_bytes(
    root: HKEY,
    subkey: &str,
    name: &str,
    kind: REG_VALUE_TYPE,
    bytes: &[u8],
) -> Result<(), OsError> {
    // An existing key is opened with KEY_SET_VALUE only: MMDevices endpoint keys allow setting
    // values but deny KEY_CREATE_SUB_KEY / KEY_WRITE (RegCreateKeyExW would fail access denied).
    let handle = match reg_open(root, subkey, KEY_SET_VALUE)
        .map_err(|code| OsError::new("RegOpenKeyExW", code))?
    {
        Some(handle) => handle,
        None => {
            reg_create(root, subkey, KEY_SET_VALUE | KEY_CREATE_SUB_KEY | KEY_WRITE)
                .map_err(|code| OsError::new("RegCreateKeyExW", code))?
                .0
        }
    };
    let value = wide(name);
    let status =
        unsafe { RegSetValueExW(handle, PCWSTR(value.as_ptr()), Some(0), kind, Some(bytes)) };
    let flushed = unsafe { RegFlushKey(handle) };
    unsafe {
        let _ = RegCloseKey(handle);
    }
    if status != ERROR_SUCCESS {
        return Err(OsError::new("RegSetValueExW", status.0));
    }
    if flushed != ERROR_SUCCESS {
        return Err(OsError::new("RegFlushKey", flushed.0));
    }
    Ok(())
}

fn reg_set_sz(root: HKEY, subkey: &str, name: &str, value: &str) -> Result<(), OsError> {
    reg_set_bytes(root, subkey, name, REG_SZ, &encode_sz(value))
}

fn reg_set_multi(root: HKEY, subkey: &str, name: &str, values: &[String]) -> Result<(), OsError> {
    reg_set_bytes(root, subkey, name, REG_MULTI_SZ, &encode_multi(values))
}

fn reg_delete_value(root: HKEY, subkey: &str, name: &str) -> Result<(), OsError> {
    let Some(handle) = reg_open(root, subkey, KEY_SET_VALUE)
        .map_err(|code| OsError::new("RegOpenKeyExW", code))?
    else {
        return Ok(());
    };
    let value = wide(name);
    let status = unsafe { RegDeleteValueW(handle, PCWSTR(value.as_ptr())) };
    unsafe {
        let _ = RegCloseKey(handle);
    }
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(OsError::new("RegDeleteValueW", status.0))
    }
}

fn reg_delete_tree(root: HKEY, subkey: &str) -> Result<(), OsError> {
    let children =
        reg_enum_subkeys(root, subkey).map_err(|code| OsError::new("RegEnumKeyExW", code))?;
    for child in children {
        reg_delete_tree(root, &format!("{subkey}\\{child}"))?;
    }
    let key = wide(subkey);
    let status = unsafe { RegDeleteKeyExW(root, PCWSTR(key.as_ptr()), KEY_WOW64_64KEY.0, None) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(OsError::new("RegDeleteKeyExW", status.0))
    }
}

fn reg_read_sz(root: HKEY, subkey: &str, name: &str) -> Option<String> {
    let (kind, bytes) = reg_get_raw(root, subkey, name)?;
    if kind == REG_SZ.0 {
        decode_sz(&bytes)
    } else {
        None
    }
}

fn reg_read_dword(root: HKEY, subkey: &str, name: &str) -> Option<u32> {
    let (kind, bytes) = reg_get_raw(root, subkey, name)?;
    if kind == REG_DWORD.0 && bytes.len() >= 4 {
        Some(u32::from_le_bytes(bytes[..4].try_into().ok()?))
    } else {
        None
    }
}

fn reg_read_list_value(root: HKEY, subkey: &str, name: &str) -> FxValue<Vec<String>> {
    match reg_get_raw_on(root, subkey, name) {
        Err(_) => FxValue::Malformed,
        Ok(None) => FxValue::Absent,
        Ok(Some((kind, bytes))) => {
            if kind == REG_MULTI_SZ.0 {
                decode_multi_sz(&bytes).map_or(FxValue::Malformed, FxValue::Present)
            } else if kind == REG_SZ.0 {
                decode_sz(&bytes).map_or(FxValue::Malformed, |text| {
                    if text.trim().is_empty() {
                        FxValue::Present(Vec::new())
                    } else {
                        FxValue::Present(vec![text])
                    }
                })
            } else {
                FxValue::Malformed
            }
        }
    }
}

// -------------------------------------------------------------------------------------------------
// Security descriptors, privileges, DLL PE
// -------------------------------------------------------------------------------------------------

struct Sd(PSECURITY_DESCRIPTOR);

impl Sd {
    fn from_sddl(sddl: &str) -> Result<Self, u32> {
        let text = wide(sddl);
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(text.as_ptr()),
                SDDL_REVISION_1,
                &raw mut descriptor,
                None,
            )
        }
        .map_err(|error| code_of(&error))?;
        Ok(Self(descriptor))
    }
}

impl Drop for Sd {
    fn drop(&mut self) {
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.0.0)));
        }
    }
}

fn sd_to_dacl_sddl(sd: PSECURITY_DESCRIPTOR) -> Result<String, u32> {
    let mut sddl = PWSTR::null();
    unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            sd,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &raw mut sddl,
            None,
        )
    }
    .map_err(|error| code_of(&error))?;
    let text = unsafe { sddl.to_string() }.map_err(|_| 1337_u32);
    unsafe {
        let _ = LocalFree(Some(HLOCAL(sddl.0.cast())));
    }
    text
}

fn key_dacl_sddl(handle: HKEY) -> Result<String, u32> {
    let mut needed = 0_u32;
    let status =
        unsafe { RegGetKeySecurity(handle, DACL_SECURITY_INFORMATION, None, &raw mut needed) };
    if status != ERROR_SUCCESS && status != windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER {
        return Err(status.0);
    }
    let mut buffer = vec![0_u8; needed as usize];
    let status = unsafe {
        RegGetKeySecurity(
            handle,
            DACL_SECURITY_INFORMATION,
            Some(PSECURITY_DESCRIPTOR(buffer.as_mut_ptr().cast())),
            &raw mut needed,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(status.0);
    }
    sd_to_dacl_sddl(PSECURITY_DESCRIPTOR(buffer.as_mut_ptr().cast()))
}

fn set_key_dacl(handle: HKEY, sd: &Sd) -> Result<(), OsError> {
    let status = unsafe {
        RegSetKeySecurity(
            handle,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            sd.0,
        )
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(OsError::new("RegSetKeySecurity", status.0))
    }
}

fn enable_privilege(token: HANDLE, name: PCWSTR) -> Result<(), OsError> {
    let mut luid = windows::Win32::Foundation::LUID::default();
    unsafe { LookupPrivilegeValueW(None, name, &raw mut luid) }
        .map_err(|error| os_error("LookupPrivilegeValueW", &error))?;
    let privileges = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [windows::Win32::Security::LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    unsafe { AdjustTokenPrivileges(token, false, Some(&raw const privileges), 0, None, None) }
        .map_err(|error| os_error("AdjustTokenPrivileges", &error))?;
    let last = unsafe { GetLastError().0 };
    if last != 0 {
        return Err(OsError::new("AdjustTokenPrivileges", last));
    }
    Ok(())
}

fn enable_backup_restore_privileges() -> Result<(), OsError> {
    let mut token = HANDLE::default();
    unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &raw mut token,
        )
    }
    .map_err(|error| os_error("OpenProcessToken", &error))?;
    let result = enable_privilege(token, SE_RESTORE_NAME)
        .and_then(|()| enable_privilege(token, SE_BACKUP_NAME));
    unsafe {
        let _ = CloseHandle(token);
    }
    result
}

/// Whether `path` is a PE file whose machine matches `arch`; reads at most the first 4 KiB.
fn read_pe_ok(path: &Path, arch: NativeArch) -> Result<bool, OsError> {
    let expected = match arch {
        NativeArch::X64 => IMAGE_FILE_MACHINE_AMD64.0,
        NativeArch::Arm64 => IMAGE_FILE_MACHINE_ARM64.0,
        NativeArch::Other => return Ok(false),
    };
    let file = std::fs::File::open(path).map_err(|error| {
        OsError::new(
            "File::open",
            error.raw_os_error().unwrap_or(5).cast_unsigned(),
        )
    })?;
    let mut bytes = Vec::with_capacity(4096);
    file.take(4096).read_to_end(&mut bytes).map_err(|error| {
        OsError::new(
            "File::read",
            error.raw_os_error().unwrap_or(5).cast_unsigned(),
        )
    })?;
    if bytes.len() < 0x40 || &bytes[0..2] != b"MZ" {
        return Ok(false);
    }
    let pe_off = u32::from_le_bytes([bytes[0x3C], bytes[0x3D], bytes[0x3E], bytes[0x3F]]) as usize;
    let Some(header) = bytes.get(pe_off..pe_off.saturating_add(6)) else {
        return Ok(false);
    };
    if &header[0..4] != b"PE\0\0" {
        return Ok(false);
    }
    let machine = u16::from_le_bytes([header[4], header[5]]);
    Ok(machine == expected)
}

fn file_exists(path: &Path) -> bool {
    match std::fs::metadata(path) {
        Ok(meta) => meta.is_file(),
        Err(_) => false,
    }
}

// -------------------------------------------------------------------------------------------------
// Shell / session / process facts
// -------------------------------------------------------------------------------------------------

fn native_arch() -> NativeArch {
    let mut process_machine = IMAGE_FILE_MACHINE(0);
    let mut native_machine = IMAGE_FILE_MACHINE(0);
    let result = unsafe {
        IsWow64Process2(
            GetCurrentProcess(),
            &raw mut process_machine,
            Some(&raw mut native_machine),
        )
    };
    if result.is_err() {
        return NativeArch::Other;
    }
    if native_machine == IMAGE_FILE_MACHINE_AMD64 {
        NativeArch::X64
    } else if native_machine == IMAGE_FILE_MACHINE_ARM64 {
        NativeArch::Arm64
    } else {
        NativeArch::Other
    }
}

fn wts_string(session_id: u32, class: WTS_INFO_CLASS) -> Option<String> {
    let mut buffer = PWSTR::null();
    let mut bytes = 0_u32;
    unsafe {
        WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            session_id,
            class,
            &raw mut buffer,
            &raw mut bytes,
        )
    }
    .ok()?;
    if buffer.is_null() {
        return None;
    }
    let text = unsafe { buffer.to_string() }.ok();
    unsafe {
        WTSFreeMemory(buffer.0.cast());
    }
    text.map(|value| value.trim().to_owned())
}

fn sid_string(sid: PSID) -> Option<String> {
    let mut text = PWSTR::null();
    unsafe { ConvertSidToStringSidW(sid, &raw mut text) }.ok()?;
    let result = unsafe { text.to_string() }.ok();
    unsafe {
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
    }
    result
}

/// The active console user's SID per rev 3 §4.3 / SEC-5: `WTSGetActiveConsoleSessionId` →
/// `WTSQuerySessionInformationW(WTSUserName, WTSDomainName)` → `LookupAccountNameW` →
/// `ConvertSidToStringSidW`. Never `WTSQueryUserToken`, never a fallback to `IU`.
///
/// Fail-closed decision (MIC-A13): no fallback to `S-1-5-18` (SYSTEM). Task C itself runs as
/// SYSTEM, so a SYSTEM fallback would read SYSTEM's hive instead of the console user's record;
/// an unresolvable console SID reads as `None` and means "no change" (no capture registration is
/// added or removed). Only an already-resolved `S-1-…` console SID is used for the hive path.
fn console_user_sid() -> Option<String> {
    let session_id = unsafe { WTSGetActiveConsoleSessionId() };
    if session_id == u32::MAX {
        return None;
    }
    let user = wts_string(session_id, WTSUserName).filter(|u| !u.is_empty())?;
    let name = match wts_string(session_id, WTSDomainName).filter(|d| !d.is_empty()) {
        Some(domain) => format!("{domain}\\{user}"),
        None => user,
    };
    let account = wide(&name);
    let mut sid_size = 0_u32;
    let mut domain_size = 0_u32;
    let mut kind = SID_NAME_USE::default();
    let _ = unsafe {
        LookupAccountNameW(
            PCWSTR::null(),
            PCWSTR(account.as_ptr()),
            None,
            &raw mut sid_size,
            None,
            &raw mut domain_size,
            &raw mut kind,
        )
    };
    if sid_size == 0 {
        return None;
    }
    let mut sid = vec![0_u64; (sid_size as usize).div_ceil(size_of::<u64>())];
    let mut domain = vec![0_u16; domain_size.max(1) as usize];
    unsafe {
        LookupAccountNameW(
            PCWSTR::null(),
            PCWSTR(account.as_ptr()),
            Some(PSID(sid.as_mut_ptr().cast())),
            &raw mut sid_size,
            Some(PWSTR(domain.as_mut_ptr())),
            &raw mut domain_size,
            &raw mut kind,
        )
    }
    .ok()?;
    sid_string(PSID(sid.as_mut_ptr().cast()))
}

/// `FxSound.exe` running? Fail closed: a process-list failure counts as running.
fn fxsound_process_running() -> bool {
    let snapshot = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(handle) => handle,
        Err(_) => return true,
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(0),
        ..PROCESSENTRY32W::default()
    };
    let mut running = false;
    if unsafe { Process32FirstW(snapshot, &raw mut entry) }.is_ok() {
        loop {
            let name: String = {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&u| u == 0)
                    .unwrap_or(entry.szExeFile.len());
                String::from_utf16_lossy(&entry.szExeFile[..end])
            };
            if name.eq_ignore_ascii_case("FxSound.exe") {
                running = true;
                break;
            }
            if unsafe { Process32NextW(snapshot, &raw mut entry) }.is_err() {
                break;
            }
        }
    } else {
        // Cannot enumerate: fail closed.
        running = true;
    }
    unsafe {
        let _ = CloseHandle(snapshot);
    }
    running
}

// -------------------------------------------------------------------------------------------------
// Endpoints
// -------------------------------------------------------------------------------------------------

fn devnode_prop_string(
    devnode: u32,
    key: &windows::Win32::Foundation::DEVPROPKEY,
) -> Option<String> {
    let mut kind = DEVPROPTYPE(0);
    let mut bytes = 0_u32;
    let _ = unsafe {
        windows::Win32::Devices::DeviceAndDriverInstallation::CM_Get_DevNode_PropertyW(
            devnode,
            key,
            &raw mut kind,
            None,
            &raw mut bytes,
            0,
        )
    };
    if bytes == 0 || kind != DEVPROP_TYPE_STRING {
        return None;
    }
    let mut buffer = vec![0_u8; bytes as usize];
    let status = unsafe {
        windows::Win32::Devices::DeviceAndDriverInstallation::CM_Get_DevNode_PropertyW(
            devnode,
            key,
            &raw mut kind,
            Some(buffer.as_mut_ptr()),
            &raw mut bytes,
            0,
        )
    };
    if status != CR_SUCCESS {
        return None;
    }
    decode_sz(&buffer)
}

fn devnode_prop_list(devnode: u32, key: &windows::Win32::Foundation::DEVPROPKEY) -> Vec<String> {
    let mut kind = DEVPROPTYPE(0);
    let mut bytes = 0_u32;
    let _ = unsafe {
        windows::Win32::Devices::DeviceAndDriverInstallation::CM_Get_DevNode_PropertyW(
            devnode,
            key,
            &raw mut kind,
            None,
            &raw mut bytes,
            0,
        )
    };
    if bytes == 0 || kind != DEVPROP_TYPE_STRING_LIST {
        return Vec::new();
    }
    let mut buffer = vec![0_u8; bytes as usize];
    let status = unsafe {
        windows::Win32::Devices::DeviceAndDriverInstallation::CM_Get_DevNode_PropertyW(
            devnode,
            key,
            &raw mut kind,
            Some(buffer.as_mut_ptr()),
            &raw mut bytes,
            0,
        )
    };
    if status != CR_SUCCESS {
        return Vec::new();
    }
    decode_multi_sz(&buffer).unwrap_or_default()
}

struct ParentFacts {
    enumerator: String,
    service: Option<String>,
    hardware_ids: Vec<String>,
    compatible_ids: Vec<String>,
    devnode_working: bool,
}

fn parent_devnode_facts(guid: &str) -> ParentFacts {
    let empty = ParentFacts {
        enumerator: String::new(),
        service: None,
        hardware_ids: Vec::new(),
        compatible_ids: Vec::new(),
        devnode_working: false,
    };
    let endpoint_id = format!("{{0.0.0.00000000}}.{guid}");
    let swd = wide(&format!(r"SWD\MMDEVAPI\{endpoint_id}"));
    let mut devnode = 0_u32;
    let located = unsafe {
        CM_Locate_DevNodeW(
            &raw mut devnode,
            PCWSTR(swd.as_ptr()),
            CM_LOCATE_DEVNODE_PHANTOM,
        )
    };
    if located != CR_SUCCESS {
        return empty;
    }
    let mut parent = 0_u32;
    if unsafe { CM_Get_Parent(&raw mut parent, devnode, 0) } != CR_SUCCESS {
        return empty;
    }
    let enumerator =
        devnode_prop_string(parent, &DEVPKEY_Device_EnumeratorName).unwrap_or_default();
    let service = devnode_prop_string(parent, &DEVPKEY_Device_Service);
    let hardware_ids = devnode_prop_list(parent, &DEVPKEY_Device_HardwareIds);
    let compatible_ids = devnode_prop_list(parent, &DEVPKEY_Device_CompatibleIds);
    let mut status = CM_DEVNODE_STATUS_FLAGS(0);
    let mut problem = CM_PROB(0);
    let status_ok = unsafe { CM_Get_DevNode_Status(&raw mut status, &raw mut problem, parent, 0) }
        == CR_SUCCESS
        && problem.0 == 0;
    ParentFacts {
        enumerator,
        service,
        hardware_ids,
        compatible_ids,
        devnode_working: status_ok,
    }
}

fn endpoint_fx_path(guid: &str) -> String {
    format!(r"{RENDER_ROOT}\{guid}\FxProperties")
}

fn endpoint_props_path(guid: &str) -> String {
    format!(r"{RENDER_ROOT}\{guid}\Properties")
}

fn read_endpoint_inner(guid: &str) -> Result<Option<EndpointSnapshot>, OsError> {
    if !decide::is_braced_guid(guid) {
        return Ok(None);
    }
    let endpoint_key = format!(r"{RENDER_ROOT}\{guid}");
    match reg_key_exists(HKEY_LOCAL_MACHINE, &endpoint_key) {
        Ok(true) => {}
        Ok(false) => return Ok(None),
        Err(code) => return Err(OsError::new("RegOpenKeyExW(Render endpoint)", code)),
    }
    let props = endpoint_props_path(guid);
    let fx = endpoint_fx_path(guid);
    let friendly_name = reg_read_sz(HKEY_LOCAL_MACHINE, &props, PKEY_DEVICE_FRIENDLY_NAME)
        .or_else(|| reg_read_sz(HKEY_LOCAL_MACHINE, &props, PKEY_DEVICE_DESC))
        .unwrap_or_default();
    let adapter_name = reg_read_sz(
        HKEY_LOCAL_MACHINE,
        &props,
        PKEY_DEVICE_INTERFACE_FRIENDLY_NAME,
    )
    .unwrap_or_default();
    let combined_bluetooth =
        reg_value_present(HKEY_LOCAL_MACHINE, &props, PKEY_COMBINED_BLUETOOTH).unwrap_or(true);
    let parent = parent_devnode_facts(guid);
    let has_fx_properties = match reg_key_exists(HKEY_LOCAL_MACHINE, &fx) {
        Ok(present) => present,
        Err(code) => return Err(OsError::new("RegOpenKeyExW(FxProperties)", code)),
    };

    let (
        disable_sysfx,
        effect_pack_active,
        composite_efx,
        single_efx,
        efx_modes,
        composite_mfx,
        single_mfx,
    ) = if has_fx_properties {
        let disable = match reg_get_raw_on(HKEY_LOCAL_MACHINE, &fx, PKEY_DISABLE_SYSFX_KEY) {
            Err(_) => FxValue::Malformed,
            Ok(Some((kind, bytes))) => {
                if kind == REG_DWORD.0 && bytes.len() >= 4 {
                    FxValue::Present(u32::from_le_bytes(bytes[..4].try_into().unwrap_or([0; 4])))
                } else {
                    FxValue::Malformed
                }
            }
            Ok(None) => {
                // Fallback to the endpoint Properties key (correction 2).
                match reg_get_raw_on(HKEY_LOCAL_MACHINE, &props, PKEY_DISABLE_SYSFX_KEY) {
                    Err(_) => FxValue::Malformed,
                    Ok(None) => FxValue::Absent,
                    Ok(Some((kind, bytes))) => {
                        if kind == REG_DWORD.0 && bytes.len() >= 4 {
                            FxValue::Present(u32::from_le_bytes(
                                bytes[..4].try_into().unwrap_or([0; 4]),
                            ))
                        } else {
                            FxValue::Malformed
                        }
                    }
                }
            }
        };
        let effect_pack = match reg_get_raw_on(HKEY_LOCAL_MACHINE, &fx, PKEY_EFFECT_PACK_NAME) {
            Err(_) => FxValue::Malformed,
            Ok(None) => FxValue::Absent,
            Ok(Some(_)) => {
                match reg_get_raw_on(HKEY_LOCAL_MACHINE, &fx, PKEY_EFFECT_PACK_ENABLED) {
                    Err(_) => FxValue::Malformed,
                    Ok(None) => FxValue::Present(false),
                    Ok(Some((kind, bytes))) => {
                        if kind == REG_DWORD.0 && bytes.len() >= 4 {
                            let value = u32::from_le_bytes(bytes[..4].try_into().unwrap_or([0; 4]));
                            FxValue::Present(value == 1)
                        } else {
                            FxValue::Malformed
                        }
                    }
                }
            }
        };
        (
            disable,
            effect_pack,
            reg_read_list_value(HKEY_LOCAL_MACHINE, &fx, decide::PKEY_COMPOSITE_EFX),
            reg_read_list_value(HKEY_LOCAL_MACHINE, &fx, decide::PKEY_SINGLE_EFX),
            reg_read_list_value(HKEY_LOCAL_MACHINE, &fx, decide::PKEY_EFX_MODES_KEY),
            reg_read_list_value(HKEY_LOCAL_MACHINE, &fx, decide::PKEY_COMPOSITE_MFX),
            reg_read_list_value(HKEY_LOCAL_MACHINE, &fx, decide::PKEY_SINGLE_MFX),
        )
    } else {
        (
            FxValue::Absent,
            FxValue::Absent,
            FxValue::Absent,
            FxValue::Absent,
            FxValue::Absent,
            FxValue::Absent,
            FxValue::Absent,
        )
    };
    let context_path = format!(r"{fx}\{APO_CONTEXT_GUID}");
    let context_key_present =
        match context_present(reg_key_exists(HKEY_LOCAL_MACHINE, &context_path)) {
            Ok(present) => present,
            Err(code) => return Err(OsError::new("RegOpenKeyExW(Context)", code)),
        };
    Ok(Some(EndpointSnapshot {
        guid: guid.to_owned(),
        friendly_name,
        adapter_name,
        enumerator: parent.enumerator,
        service: parent.service,
        hardware_ids: parent.hardware_ids,
        compatible_ids: parent.compatible_ids,
        devnode_working: parent.devnode_working,
        combined_bluetooth,
        has_fx_properties,
        disable_sysfx,
        effect_pack_active,
        composite_efx,
        single_efx,
        efx_modes,
        composite_mfx,
        single_mfx,
        context_key_present,
    }))
}

// -------------------------------------------------------------------------------------------------
// Context keys with REG_OPTION_BACKUP_RESTORE
// -------------------------------------------------------------------------------------------------

fn backup_open_create(path: &str, access: u32) -> Result<(HKEY, bool), OsError> {
    let key = wide(path);
    let mut handle = HKEY::default();
    let mut disposition = REG_CREATE_KEY_DISPOSITION::default();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_BACKUP_RESTORE,
            REG_SAM_FLAGS(access | KEY_WOW64_64KEY.0),
            None,
            &raw mut handle,
            Some(&raw mut disposition),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(OsError::new("RegCreateKeyExW(backup)", status.0));
    }
    Ok((handle, disposition == REG_CREATED_NEW_KEY))
}

fn ensure_backup_key(path: &str, sddl: &str) -> Result<bool, OsError> {
    const READ_CONTROL: u32 = 0x0002_0000;
    const ACCESS_WRITE_DAC: u32 = 0x0004_0000;
    let sd = Sd::from_sddl(sddl)
        .map_err(|code| OsError::new("ConvertStringSecurityDescriptor", code))?;
    let wanted = sd_to_dacl_sddl(sd.0).map_err(|code| OsError::new("DACL canonical", code))?;
    let access = KEY_CREATE_SUB_KEY.0 | KEY_WRITE.0 | READ_CONTROL | ACCESS_WRITE_DAC;
    let (handle, created) = backup_open_create(path, access)?;
    let current = key_dacl_sddl(handle);
    let mut changed = created;
    if created || !matches!(&current, Ok(text) if *text == wanted) {
        if let Err(error) = set_key_dacl(handle, &sd) {
            unsafe {
                let _ = RegCloseKey(handle);
            }
            return Err(error);
        }
        changed = true;
    }
    let read_back = key_dacl_sddl(handle);
    unsafe {
        let _ = RegCloseKey(handle);
    }
    match read_back {
        Ok(text) if text == wanted => Ok(changed),
        Ok(_) => Err(OsError::new("context DACL read-back", 0)),
        Err(code) => Err(OsError::new("RegGetKeySecurity", code)),
    }
}

fn backup_key_exists(path: &str) -> bool {
    matches!(reg_key_exists(HKEY_LOCAL_MACHINE, path), Ok(true))
}

fn delete_backup_key(path: &str) -> Result<(), OsError> {
    const ACCESS_DELETE: u32 = 0x0001_0000;
    const STATUS_OBJECT_NAME_NOT_FOUND: i32 = 0xC000_0034_u32 as i32;
    let key = wide(path);
    let mut handle = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            Some(REG_OPTION_BACKUP_RESTORE.0),
            REG_SAM_FLAGS(ACCESS_DELETE | KEY_ENUMERATE_SUB_KEYS.0 | KEY_WOW64_64KEY.0),
            &raw mut handle,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    if status != ERROR_SUCCESS {
        return Err(OsError::new("RegOpenKeyExW(delete)", status.0));
    }
    // Collect children first, delete them with the backup-restore open, then this key.
    let mut children = Vec::new();
    let mut index = 0_u32;
    loop {
        let mut buffer = [0_u16; 256];
        let mut length = buffer.len() as u32;
        let status = unsafe {
            RegEnumKeyExW(
                handle,
                index,
                Some(PWSTR(buffer.as_mut_ptr())),
                &raw mut length,
                None,
                None,
                None,
                None,
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status != ERROR_SUCCESS {
            unsafe {
                let _ = RegCloseKey(handle);
            }
            return Err(OsError::new("RegEnumKeyExW", status.0));
        }
        children.push(String::from_utf16_lossy(&buffer[..length as usize]));
        index += 1;
    }
    for child in children {
        if let Err(error) = delete_backup_key(&format!(r"{path}\{child}")) {
            unsafe {
                let _ = RegCloseKey(handle);
            }
            return Err(error);
        }
    }
    let nt = unsafe { NtDeleteKey(handle) };
    unsafe {
        let _ = RegCloseKey(handle);
    }
    if nt < 0 && nt != STATUS_OBJECT_NAME_NOT_FOUND {
        return Err(OsError::new("NtDeleteKey", nt.cast_unsigned()));
    }
    Ok(())
}

// -------------------------------------------------------------------------------------------------
// Services
// -------------------------------------------------------------------------------------------------

const AUDIOSRV: &str = "Audiosrv";

struct Scm(SC_HANDLE);
impl Drop for Scm {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}
struct Svc(SC_HANDLE);
impl Drop for Svc {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

fn open_audio_service(access: u32) -> Result<(Scm, Svc), OsError> {
    let scm = unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }
        .map_err(|error| os_error("OpenSCManagerW", &error))?;
    let scm = Scm(scm);
    let name = wide(AUDIOSRV);
    let svc = unsafe { OpenServiceW(scm.0, PCWSTR(name.as_ptr()), access) }
        .map_err(|error| os_error("OpenServiceW(Audiosrv)", &error))?;
    Ok((scm, Svc(svc)))
}

fn service_process_status(svc: SC_HANDLE) -> Result<SERVICE_STATUS_PROCESS, OsError> {
    // The structure itself is the buffer, so it is aligned for what is read from it.
    let mut info = SERVICE_STATUS_PROCESS::default();
    let mut needed = 0_u32;
    // SAFETY: `info` is plain integers, valid for any bytes, and nothing else refers to it while
    // the slice over exactly its bytes lives.
    unsafe {
        let bytes = std::slice::from_raw_parts_mut(
            (&raw mut info).cast::<u8>(),
            size_of::<SERVICE_STATUS_PROCESS>(),
        );
        QueryServiceStatusEx(svc, SC_STATUS_PROCESS_INFO, Some(bytes), &raw mut needed)
    }
    .map_err(|error| os_error("QueryServiceStatusEx", &error))?;
    Ok(info)
}

fn query_audiosrv() -> Result<AudiosrvStatus, OsError> {
    let (_scm, svc) = open_audio_service(SERVICE_QUERY_STATUS)?;
    let info = service_process_status(svc.0)?;
    let running = info.dwCurrentState == SERVICE_RUNNING;
    Ok(AudiosrvStatus {
        running,
        pid: if running { info.dwProcessId } else { 0 },
    })
}

fn wait_service(svc: SC_HANDLE, target: u32, timeout: Duration) -> Result<(), OsError> {
    let deadline = Instant::now() + timeout;
    let mut status = SERVICE_STATUS::default();
    loop {
        unsafe { QueryServiceStatus(svc, &raw mut status) }
            .map_err(|error| os_error("QueryServiceStatus", &error))?;
        if status.dwCurrentState.0 == target {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(OsError::new("wait_service_state", 1460));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Whether a service that answered STOP with the error `code` may stop all the same, so that this
/// run has to see to its start: `ERROR_SERVICE_NOT_ACTIVE` (1062), it is stopped already;
/// `ERROR_SERVICE_REQUEST_TIMEOUT` (1053), it was too busy to answer within 30 s but may have the
/// request and stop later; `ERROR_SERVICE_CANNOT_ACCEPT_CTRL` (1061), it is stopping or starting.
fn may_stop_after(code: u32) -> bool {
    matches!(code, 1053 | 1061 | 1062)
}

fn request_stop(handle: SC_HANDLE) -> Result<(), OsError> {
    let mut status = SERVICE_STATUS::default();
    unsafe { ControlService(handle, SERVICE_CONTROL_STOP, &raw mut status) }.or_else(|error| {
        let code = code_of(&error);
        if may_stop_after(code) {
            Ok(())
        } else {
            Err(OsError::new("ControlService(STOP)", code))
        }
    })
}

/// One service and the time spent on it (a trait so that the waits below are tested without a
/// service and without waiting).
trait ServiceProbe {
    /// The service's current state (`SERVICE_STOPPED` and so on).
    fn state(&mut self) -> Result<SERVICE_STATUS_CURRENT_STATE, OsError>;
    /// `StartServiceW`; the error is its code.
    fn start(&mut self) -> Result<(), u32>;
    /// Wait a moment and return the time since the probe was made.
    fn pause(&mut self) -> Duration;
}

/// Wait until a service told to stop has stopped: up to `limit`, and up to `stopping_limit` while
/// it says that it is stopping, for it cannot be started before it has.
fn settle_service(probe: &mut impl ServiceProbe, limit: Duration, stopping_limit: Duration) {
    while let Ok(state) = probe.state() {
        let limit = if state == SERVICE_STOP_PENDING {
            stopping_limit
        } else {
            limit
        };
        if state == SERVICE_STOPPED || probe.pause() >= limit {
            return;
        }
    }
}

/// Start a service and wait up to `limit` until it runs. `ERROR_SERVICE_ALREADY_RUNNING` (1056)
/// is also the answer of one that is still stopping, so a service seen stopped is started again
/// until the limit.
fn start_until_running(probe: &mut impl ServiceProbe, limit: Duration) -> Result<(), OsError> {
    loop {
        match probe.start() {
            Ok(()) | Err(1056) => {}
            Err(code) => return Err(OsError::new("StartServiceW", code)),
        }
        loop {
            let state = probe.state()?;
            if state == SERVICE_RUNNING {
                return Ok(());
            }
            if probe.pause() >= limit {
                return Err(OsError::new("wait_service_state", 1460));
            }
            if state == SERVICE_STOPPED {
                break;
            }
        }
    }
}

/// [`ServiceProbe`] on an open service handle.
struct ScmProbe {
    handle: SC_HANDLE,
    since: Instant,
}

impl ScmProbe {
    fn new(handle: SC_HANDLE) -> Self {
        Self {
            handle,
            since: Instant::now(),
        }
    }
}

impl ServiceProbe for ScmProbe {
    fn state(&mut self) -> Result<SERVICE_STATUS_CURRENT_STATE, OsError> {
        let mut status = SERVICE_STATUS::default();
        unsafe { QueryServiceStatus(self.handle, &raw mut status) }
            .map_err(|error| os_error("QueryServiceStatus", &error))?;
        Ok(status.dwCurrentState)
    }

    fn start(&mut self) -> Result<(), u32> {
        unsafe { StartServiceW(self.handle, None) }.map_err(|error| code_of(&error))
    }

    fn pause(&mut self) -> Duration {
        std::thread::sleep(Duration::from_millis(100));
        self.since.elapsed()
    }
}

/// The service control calls of the Audiosrv restart, by service name (a trait so that the order
/// and the recovery of [`restart_services`] are tested without touching a service).
trait ServiceControl {
    /// Send STOP. `Ok` means the service is stopping or stopped, or may yet stop.
    fn request_stop(&mut self, name: &str) -> Result<(), OsError>;
    /// Wait until it is stopped, within the normal limit.
    fn wait_stopped(&mut self, name: &str) -> Result<(), OsError>;
    /// After a failure: wait longer for a service that is still stopping, so that it can be
    /// started again (a start while it is stopping is refused).
    fn settle(&mut self, name: &str);
    /// Start it and wait until it runs; one that runs already is no error.
    fn start(&mut self, name: &str) -> Result<(), OsError>;
}

/// Stop `dependents`, then `main`, and start them all again in the opposite order. A failure must
/// never leave the computer without sound: once a STOP was sent, every way out first tries to
/// start `main` and each service that was told to stop, going on past one that does not start.
/// The first error is returned after that.
fn restart_services<C: ServiceControl>(
    control: &mut C,
    main: &str,
    dependents: &[String],
) -> Result<(), OsError> {
    let mut told_to_stop: Vec<&str> = Vec::new();
    let mut result = Ok(());
    for name in dependents
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(main))
    {
        result = control.request_stop(name).and_then(|()| {
            told_to_stop.push(name);
            control.wait_stopped(name)
        });
        if result.is_err() {
            break;
        }
    }
    if told_to_stop.is_empty() {
        return result;
    }
    if result.is_err() {
        for name in &told_to_stop {
            control.settle(name);
        }
        if !told_to_stop.contains(&main) {
            // Not stopped by us, but the dependents need it running.
            told_to_stop.push(main);
        }
    }
    for name in told_to_stop.iter().rev() {
        let started = control.start(name);
        result = result.and(started);
    }
    result
}

/// [`ServiceControl`] on the real service manager. A handle opened to stop a service stays open
/// for its start, so the right to start it is known before it is stopped.
struct ScmControl<'a> {
    scm: &'a Scm,
    open: Vec<(String, Svc)>,
}

impl ScmControl<'_> {
    fn handle(&mut self, name: &str) -> Result<SC_HANDLE, OsError> {
        if let Some((_, svc)) = self.open.iter().find(|(open, _)| open == name) {
            return Ok(svc.0);
        }
        let name_w = wide(name);
        let svc = unsafe {
            OpenServiceW(
                self.scm.0,
                PCWSTR(name_w.as_ptr()),
                SERVICE_STOP | SERVICE_START | SERVICE_QUERY_STATUS,
            )
        }
        .map_err(|error| os_error("OpenServiceW(restart)", &error))?;
        self.open.push((name.to_owned(), Svc(svc)));
        Ok(svc)
    }
}

impl ServiceControl for ScmControl<'_> {
    fn request_stop(&mut self, name: &str) -> Result<(), OsError> {
        request_stop(self.handle(name)?)
    }

    fn wait_stopped(&mut self, name: &str) -> Result<(), OsError> {
        let limit = if name == AUDIOSRV { 15 } else { 10 };
        wait_service(
            self.handle(name)?,
            SERVICE_STOPPED.0,
            Duration::from_secs(limit),
        )
    }

    fn settle(&mut self, name: &str) {
        if let Ok(handle) = self.handle(name) {
            settle_service(
                &mut ScmProbe::new(handle),
                Duration::from_secs(20),
                Duration::from_secs(40),
            );
        }
    }

    fn start(&mut self, name: &str) -> Result<(), OsError> {
        let limit = if name == AUDIOSRV { 15 } else { 10 };
        start_until_running(
            &mut ScmProbe::new(self.handle(name)?),
            Duration::from_secs(limit),
        )
    }
}

// -------------------------------------------------------------------------------------------------
// COM lock (APO's own object inside the helpers' private Administrators namespace)
// -------------------------------------------------------------------------------------------------

struct ApoMutex {
    handle: HANDLE,
    owned: bool,
}

impl Drop for ApoMutex {
    fn drop(&mut self) {
        if self.owned {
            unsafe {
                let _ = ReleaseMutex(self.handle);
            }
        }
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

#[derive(Default)]
struct ApoLockOs {
    inner: WindowsLocks,
}

impl LockOs for ApoLockOs {
    type Namespace = Namespace;
    type Mutex = ApoMutex;

    fn create_namespace(&mut self) -> Result<Created<Self::Namespace>, u32> {
        self.inner.create_namespace()
    }

    fn open_namespace(&mut self) -> Result<Self::Namespace, u32> {
        self.inner.open_namespace()
    }

    fn create_mutex(
        &mut self,
        _namespace: &Self::Namespace,
        _name: LockName,
    ) -> Result<Self::Mutex, u32> {
        // The hardening crate's LockName has no APO variant yet; this helper creates its own
        // distinct object name inside the same Administrators-only private namespace, never the
        // driver helper's `Fxvad.Transaction` mutex.
        let sd = Sd::from_sddl(lock::OBJECT_SDDL)?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(u32::MAX),
            lpSecurityDescriptor: sd.0.0,
            bInheritHandle: BOOL(0),
        };
        let qualified = wide(&format!("{}\\{}", lock::NAMESPACE, APO_LOCK_OBJECT));
        let handle = unsafe {
            CreateMutexW(
                Some(&raw const attributes),
                false,
                PCWSTR(qualified.as_ptr()),
            )
        }
        .map_err(|error| code_of(&error))?;
        Ok(ApoMutex {
            handle,
            owned: false,
        })
    }

    fn wait(&mut self, mutex: &mut Self::Mutex, timeout: Duration) -> Wait {
        let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
        let event = unsafe { WaitForSingleObject(mutex.handle, millis) };
        if event == WAIT_OBJECT_0 {
            mutex.owned = true;
            Wait::Acquired
        } else if event == WAIT_ABANDONED {
            mutex.owned = true;
            Wait::Abandoned
        } else if event == WAIT_TIMEOUT {
            Wait::TimedOut
        } else {
            Wait::Failed(unsafe { GetLastError().0 })
        }
    }
}

fn read_state_handle(handle: HKEY) -> EngineState {
    let read = |name: &str| query_value_handle(handle, name);
    let dword = |name: &str| -> bool {
        matches!(read(name), Ok(Some((kind, bytes))) if kind == REG_DWORD.0 && bytes.len() >= 4 && u32::from_le_bytes(bytes[..4].try_into().unwrap_or([0; 4])) != 0)
    };
    let qword = |name: &str| -> u64 {
        match read(name) {
            Ok(Some((kind, bytes))) if kind == REG_QWORD.0 && bytes.len() >= 8 => {
                u64::from_le_bytes(bytes[..8].try_into().unwrap_or([0; 8]))
            }
            _ => 0,
        }
    };
    let sz = |name: &str| -> String {
        match read(name) {
            Ok(Some((kind, bytes))) if kind == REG_SZ.0 => decode_sz(&bytes).unwrap_or_default(),
            _ => String::new(),
        }
    };
    let dword_value = |name: &str| -> u32 {
        match read(name) {
            Ok(Some((kind, bytes))) if kind == REG_DWORD.0 && bytes.len() >= 4 => {
                u32::from_le_bytes(bytes[..4].try_into().unwrap_or([0; 4]))
            }
            _ => 0,
        }
    };
    let last_outcome = sz("LastOutcome");
    EngineState {
        registered: dword("Registered"),
        registered_by: sz("RegisteredBy"),
        version: sz("Version"),
        at: qword("At"),
        restart_pending: dword("RestartPending"),
        removed_by_user: dword("RemovedByUser"),
        audiosrv_pid: dword_value("AudiosrvPid"),
        boot_id: qword("BootId"),
        last_outcome: if last_outcome.is_empty() {
            OUTCOME_NOTHING.to_owned()
        } else {
            last_outcome
        },
        last_error: sz("LastError"),
        capture_restart_pending: dword("CaptureRestartPending"),
        capture_audiosrv_pid: dword_value("CaptureAudiosrvPid"),
        capture_boot_id: qword("CaptureBootId"),
        pending_removal: dword("PendingRemoval"),
        pending_remove_files: dword("PendingRemoveFiles"),
    }
}

// -------------------------------------------------------------------------------------------------
// Capture APO "CrossFX microphone" helpers (rev 4 §6.4, W12)
// -------------------------------------------------------------------------------------------------

const CAPTURE_ROOT: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture";
const PKEY_DEVICE_FORMAT: &str = "{f19f064d-082c-4e27-bc73-6882a1bb8e4c},0";
const ENGINE_REPAIR_TASK_NAME: &str = crossfx_core::apo::ENGINE_REPAIR_TASK_NAME;

/// Channel count from the endpoint `Properties` device format. MMDevices stores a binary
/// property as a serialized PROPVARIANT (`VT_BLOB`, 8-byte header) followed by the
/// `WAVEFORMATEX`/`WAVEFORMATEXTENSIBLE`; a plain `WAVEFORMATEX` is accepted too.
fn capture_format_channels(bytes: &[u8]) -> Option<u32> {
    fn at(bytes: &[u8], start: usize) -> Option<u32> {
        let s = bytes.get(start..start.checked_add(18)?)?;
        let tag = u16::from_le_bytes([s[0], s[1]]);
        if !matches!(tag, 1 | 3 | 0xFFFE) {
            return None;
        }
        let channels = u32::from(u16::from_le_bytes([s[2], s[3]]));
        (1..=64).contains(&channels).then_some(channels)
    }
    let propvariant = bytes.len() >= 8
        && bytes[0] == 0x41
        && bytes[1..4] == [0, 0, 0]
        && u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) == 1;
    if propvariant {
        at(bytes, 8)
    } else {
        at(bytes, 0)
    }
}

fn capture_fx_path(guid: &str) -> String {
    format!(r"{CAPTURE_ROOT}\{guid}\FxProperties")
}

fn capture_props_path(guid: &str) -> String {
    format!(r"{CAPTURE_ROOT}\{guid}\Properties")
}

fn parent_devnode_facts_capture(guid: &str) -> ParentFacts {
    let empty = ParentFacts {
        enumerator: String::new(),
        service: None,
        hardware_ids: Vec::new(),
        compatible_ids: Vec::new(),
        devnode_working: false,
    };
    let endpoint_id = format!("{{0.0.1.00000000}}.{guid}");
    let swd = wide(&format!(r"SWD\MMDEVAPI\{endpoint_id}"));
    let mut devnode = 0_u32;
    let located = unsafe {
        CM_Locate_DevNodeW(
            &raw mut devnode,
            PCWSTR(swd.as_ptr()),
            CM_LOCATE_DEVNODE_PHANTOM,
        )
    };
    if located != CR_SUCCESS {
        return empty;
    }
    let mut parent = 0_u32;
    if unsafe { CM_Get_Parent(&raw mut parent, devnode, 0) } != CR_SUCCESS {
        return empty;
    }
    let enumerator =
        devnode_prop_string(parent, &DEVPKEY_Device_EnumeratorName).unwrap_or_default();
    let service = devnode_prop_string(parent, &DEVPKEY_Device_Service);
    let hardware_ids = devnode_prop_list(parent, &DEVPKEY_Device_HardwareIds);
    let compatible_ids = devnode_prop_list(parent, &DEVPKEY_Device_CompatibleIds);
    let mut status = CM_DEVNODE_STATUS_FLAGS(0);
    let mut problem = CM_PROB(0);
    let status_ok = unsafe { CM_Get_DevNode_Status(&raw mut status, &raw mut problem, parent, 0) }
        == CR_SUCCESS
        && problem.0 == 0;
    ParentFacts {
        enumerator,
        service,
        hardware_ids,
        compatible_ids,
        devnode_working: status_ok,
    }
}

fn read_capture_endpoint_inner(
    guid: &str,
) -> Result<Option<crate::os::CaptureEndpointSnapshot>, OsError> {
    if !decide::is_braced_guid(guid) {
        return Ok(None);
    }
    let endpoint_key = format!(r"{CAPTURE_ROOT}\{guid}");
    match reg_key_exists(HKEY_LOCAL_MACHINE, &endpoint_key) {
        Ok(true) => {}
        Ok(false) => return Ok(None),
        Err(code) => return Err(OsError::new("RegOpenKeyExW(Capture endpoint)", code)),
    }
    let props = capture_props_path(guid);
    let fx = capture_fx_path(guid);
    let friendly_name = reg_read_sz(HKEY_LOCAL_MACHINE, &props, PKEY_DEVICE_FRIENDLY_NAME)
        .or_else(|| reg_read_sz(HKEY_LOCAL_MACHINE, &props, PKEY_DEVICE_DESC))
        .unwrap_or_default();
    let adapter_name = reg_read_sz(
        HKEY_LOCAL_MACHINE,
        &props,
        PKEY_DEVICE_INTERFACE_FRIENDLY_NAME,
    )
    .unwrap_or_default();
    let combined_bluetooth =
        reg_value_present(HKEY_LOCAL_MACHINE, &props, PKEY_COMBINED_BLUETOOTH).unwrap_or(true);
    let parent = parent_devnode_facts_capture(guid);
    let has_fx_properties = match reg_key_exists(HKEY_LOCAL_MACHINE, &fx) {
        Ok(present) => present,
        Err(code) => return Err(OsError::new("RegOpenKeyExW(FxProperties)", code)),
    };
    let read_dword = |root: HKEY, path: &str, name: &str| -> FxValue<u32> {
        match reg_get_raw_on(root, path, name) {
            Err(_) => FxValue::Malformed,
            Ok(None) => FxValue::Absent,
            Ok(Some((kind, bytes))) => {
                if kind == REG_DWORD.0 && bytes.len() >= 4 {
                    FxValue::Present(u32::from_le_bytes(bytes[..4].try_into().unwrap_or([0; 4])))
                } else {
                    FxValue::Malformed
                }
            }
        }
    };
    let (
        disable_sysfx,
        effect_pack_name,
        effect_pack_active,
        clsid_lists,
        composite_mfx,
        capture_modes,
        format_channels,
    ) = if has_fx_properties {
        let disable = match read_dword(HKEY_LOCAL_MACHINE, &fx, PKEY_DISABLE_SYSFX_KEY) {
            FxValue::Absent => read_dword(HKEY_LOCAL_MACHINE, &props, PKEY_DISABLE_SYSFX_KEY),
            other => other,
        };
        // Effect pack: read the name (`{d04e05a6-…},27`), Enabled (`…,28`) and the real Windows
        // association value (`{9e6136e0-…},100`) independently. Enabled=1 is never ignored when
        // the name is absent; a present association with no name/Enabled is treated as the active
        // pack (fail closed unless it is the exact Voice Clarity allowlist).
        let read_pack_sz = |key: &str| -> FxValue<String> {
            match reg_get_raw_on(HKEY_LOCAL_MACHINE, &fx, key) {
                Err(_) => FxValue::Malformed,
                Ok(None) => FxValue::Absent,
                Ok(Some((kind, bytes))) => {
                    if kind == REG_SZ.0 {
                        decode_sz(&bytes)
                            .map(FxValue::Present)
                            .unwrap_or(FxValue::Malformed)
                    } else {
                        FxValue::Malformed
                    }
                }
            }
        };
        let name = read_pack_sz(PKEY_EFFECT_PACK_NAME);
        let association = read_pack_sz(crossfx_core::apo::PKEY_CAPTURE_EFFECT_PACK_ASSOCIATION);
        let enabled = match reg_get_raw_on(HKEY_LOCAL_MACHINE, &fx, PKEY_EFFECT_PACK_ENABLED) {
            Err(_) => FxValue::Malformed,
            Ok(None) => FxValue::Absent,
            Ok(Some((kind, bytes))) => {
                if kind == REG_DWORD.0 && bytes.len() >= 4 {
                    let value = u32::from_le_bytes(bytes[..4].try_into().unwrap_or([0; 4]));
                    FxValue::Present(value == 1)
                } else {
                    FxValue::Malformed
                }
            }
        };
        let (pack_name, pack_active) = match (name, association, enabled) {
            (FxValue::Malformed, _, _) | (_, FxValue::Malformed, _) => {
                (FxValue::Malformed, FxValue::Malformed)
            }
            (FxValue::Absent, FxValue::Absent, FxValue::Malformed) => {
                (FxValue::Absent, FxValue::Malformed)
            }
            (FxValue::Absent, FxValue::Absent, active) => (FxValue::Absent, active),
            (FxValue::Absent, FxValue::Present(link), FxValue::Absent) => {
                (FxValue::Present(link), FxValue::Present(true))
            }
            (FxValue::Absent, FxValue::Present(link), active) => (FxValue::Present(link), active),
            (FxValue::Present(name), _, FxValue::Malformed) => {
                (FxValue::Present(name), FxValue::Malformed)
            }
            (FxValue::Present(name), _, FxValue::Absent) => {
                (FxValue::Present(name), FxValue::Present(true))
            }
            (FxValue::Present(name), _, active) => (FxValue::Present(name), active),
        };
        let mut lists = BTreeMap::new();
        let mut composite = FxValue::Absent;
        for pid in crossfx_core::apo::CAPTURE_CLSID_LIST_PIDS {
            let key = format!(
                "{},{pid}",
                crossfx_core::apo::PKEY_CAPTURE_CLSID_LISTS_FMTID
            );
            let value = reg_read_list_value(HKEY_LOCAL_MACHINE, &fx, &key);
            if pid == 14 {
                composite = value.clone();
            }
            lists.insert(pid, value);
        }
        let capture_modes = reg_read_list_value(
            HKEY_LOCAL_MACHINE,
            &fx,
            crossfx_core::apo::PKEY_CAPTURE_MFX_MODES,
        );
        // PKEY_Device_Format is a REG_BINARY serialized PROPVARIANT (VT_BLOB header, then a
        // WAVEFORMATEX/WAVEFORMATEXTENSIBLE); a wrong type or malformed blob fails closed.
        let format_channels = match reg_get_raw_on(HKEY_LOCAL_MACHINE, &props, PKEY_DEVICE_FORMAT) {
            Err(_) => FxValue::Malformed,
            Ok(None) => FxValue::Absent,
            Ok(Some((kind, bytes))) if kind == REG_BINARY.0 => {
                match capture_format_channels(&bytes) {
                    Some(channels) => FxValue::Present(channels),
                    None => FxValue::Malformed,
                }
            }
            Ok(Some(_)) => FxValue::Malformed,
        };
        (
            disable,
            pack_name,
            pack_active,
            lists,
            composite,
            capture_modes,
            format_channels,
        )
    } else {
        (
            FxValue::Absent,
            FxValue::Absent,
            FxValue::Absent,
            BTreeMap::new(),
            FxValue::Absent,
            FxValue::Absent,
            FxValue::Absent,
        )
    };
    let context_path = format!(r"{fx}\{APO_CONTEXT_GUID}");
    let context_key_present =
        match context_present(reg_key_exists(HKEY_LOCAL_MACHINE, &context_path)) {
            Ok(present) => present,
            Err(code) => return Err(OsError::new("RegOpenKeyExW(Context)", code)),
        };
    Ok(Some(crate::os::CaptureEndpointSnapshot {
        guid: guid.to_owned(),
        friendly_name,
        adapter_name,
        enumerator: parent.enumerator,
        service: parent.service,
        hardware_ids: parent.hardware_ids,
        compatible_ids: parent.compatible_ids,
        devnode_working: parent.devnode_working,
        has_fx_properties,
        disable_sysfx,
        effect_pack_name,
        effect_pack_active,
        combined_bluetooth,
        clsid_lists,
        composite_mfx,
        capture_modes,
        format_channels,
        context_key_present,
        container_id: reg_get_raw_on(
            HKEY_LOCAL_MACHINE,
            &props,
            crossfx_core::apo_vendor::PKEY_CONTAINER_ID,
        )
        .ok()
        .flatten()
        .filter(|(kind, _)| *kind == REG_BINARY.0)
        .and_then(|(_, bytes)| crossfx_core::apo_vendor::container_id(&bytes)),
        // The low bits are the DEVICE_STATE_* value, the high ones Windows' own; "not present"
        // and "unplugged" are the two that say the device is not there.
        present: reg_read_dword(HKEY_LOCAL_MACHINE, &endpoint_key, "DeviceState")
            .is_some_and(|state| matches!(state & 0xF, 1 | 2)),
    }))
}

/// Write a text value into a key only administrators may write, flush it and read it back.
fn write_protected_text(
    path: &str,
    access: journal::KeyAccess,
    name: &str,
    text: String,
) -> Result<(), OsError> {
    let mut key = ProtectedKey::open(path, access)
        .map_err(|error| journal_error("ProtectedKey::open(journal)", error))?;
    key.write(name, &RegValue::Sz(text.clone()))
        .map_err(|error| journal_error("RegSetValueExW(journal)", error))?;
    key.flush()
        .map_err(|error| journal_error("RegFlushKey(journal)", error))?;
    let read_back = key
        .read(name)
        .map_err(|error| journal_error("RegQueryValueExW(journal)", error))?;
    match read_back {
        Some(RegValue::Sz(read)) if read == text => Ok(()),
        _ => Err(OsError::new("journal read-back", 0)),
    }
}

/// The key one of the compiled-in endpoint values lives in; `None` for a name that is not an
/// endpoint's.
fn setting_path(flow: Flow, guid: &str, key: SettingKey) -> Option<String> {
    if !decide::is_braced_guid(guid) || !key.allowed_on(flow) {
        return None;
    }
    Some(match (flow, key.in_fx_properties()) {
        (Flow::Capture, true) => capture_fx_path(guid),
        (Flow::Capture, false) => capture_props_path(guid),
        (Flow::Render, true) => endpoint_fx_path(guid),
        (Flow::Render, false) => endpoint_props_path(guid),
    })
}

/// A value of the console user's `HKCU\Software\CrossFX\Mode`; `None` when absent, unreadable or
/// nobody is at the console. No SYSTEM fallback (see `console_user_sid`).
fn read_console_mode_value(name: &str) -> Option<String> {
    let sid = console_user_sid()?;
    if !sid.starts_with("S-1-") {
        return None;
    }
    reg_read_sz(HKEY_USERS, &format!(r"{sid}\{MODE_KEY_SUFFIX}"), name)
}

fn capture_clsid() -> &'static str {
    crossfx_core::apo::CLSID_CAPTURE_APO
}

fn read_com_state_for(clsid: &str) -> Result<ComState, OsError> {
    let clsid_path = format!(r"{CLSID_ROOT}\{clsid}");
    let inproc_path = format!(r"{CLSID_ROOT}\{clsid}\InprocServer32");
    let audio_path = format!(r"{AUDIO_ENGINE_ROOT}\{clsid}");
    let clsid_key_exists = reg_key_exists(HKEY_LOCAL_MACHINE, &clsid_path)
        .map_err(|code| OsError::new("RegOpenKeyExW(CLSID)", code))?;
    let inproc_key_exists = if clsid_key_exists {
        reg_key_exists(HKEY_LOCAL_MACHINE, &inproc_path)
            .map_err(|code| OsError::new("RegOpenKeyExW(InprocServer32)", code))?
    } else {
        false
    };
    let audio_engine_key_exists = reg_key_exists(HKEY_LOCAL_MACHINE, &audio_path)
        .map_err(|code| OsError::new("RegOpenKeyExW(AudioProcessingObjects)", code))?;
    let clsid_default = reg_read_sz(HKEY_LOCAL_MACHINE, &clsid_path, "");
    let inproc_default = reg_read_sz(HKEY_LOCAL_MACHINE, &inproc_path, "");
    let threading_model = reg_read_sz(HKEY_LOCAL_MACHINE, &inproc_path, "ThreadingModel");
    let mut audio_engine_values = BTreeMap::new();
    for name in COM_AUDIO_ENGINE_VALUE_NAMES {
        let value = if audio_engine_key_exists {
            reg_get_raw(HKEY_LOCAL_MACHINE, &audio_path, name)
                .map(|(kind, bytes)| decode_reg_data(kind, &bytes))
        } else {
            None
        };
        audio_engine_values.insert(name.to_owned(), value);
    }
    Ok(ComState {
        clsid_key_exists,
        clsid_default,
        inproc_key_exists,
        inproc_default,
        threading_model,
        audio_engine_key_exists,
        audio_engine_values,
    })
}

fn write_com_for(clsid: &str, dll_path: &str, desired: ComState) -> Result<(), OsError> {
    let clsid_path = format!(r"{CLSID_ROOT}\{clsid}");
    let inproc_path = format!(r"{CLSID_ROOT}\{clsid}\InprocServer32");
    let audio_path = format!(r"{AUDIO_ENGINE_ROOT}\{clsid}");
    reg_set_sz(
        HKEY_LOCAL_MACHINE,
        &clsid_path,
        "",
        desired.clsid_default.as_deref().unwrap_or_default(),
    )?;
    reg_set_sz(
        HKEY_LOCAL_MACHINE,
        &inproc_path,
        "",
        desired.inproc_default.as_deref().unwrap_or(dll_path),
    )?;
    reg_set_sz(
        HKEY_LOCAL_MACHINE,
        &inproc_path,
        "ThreadingModel",
        desired.threading_model.as_deref().unwrap_or_default(),
    )?;
    for name in COM_AUDIO_ENGINE_VALUE_NAMES {
        if let Some(Some(value)) = desired.audio_engine_values.get(name) {
            let (kind, bytes) = reg_data_bytes(value);
            reg_set_bytes(HKEY_LOCAL_MACHINE, &audio_path, name, kind, &bytes)?;
        }
    }
    Ok(())
}

fn restore_com_for(clsid: &str, prior: &ComState) -> Result<(), OsError> {
    let clsid_path = format!(r"{CLSID_ROOT}\{clsid}");
    let inproc_path = format!(r"{CLSID_ROOT}\{clsid}\InprocServer32");
    let audio_path = format!(r"{AUDIO_ENGINE_ROOT}\{clsid}");
    if !prior.clsid_key_exists {
        reg_delete_tree(HKEY_LOCAL_MACHINE, &clsid_path)?;
    } else {
        match &prior.clsid_default {
            Some(value) => reg_set_sz(HKEY_LOCAL_MACHINE, &clsid_path, "", value)?,
            None => reg_delete_value(HKEY_LOCAL_MACHINE, &clsid_path, "")?,
        }
    }
    let clsid_still = reg_key_exists(HKEY_LOCAL_MACHINE, &clsid_path).unwrap_or(true);
    if clsid_still {
        if !prior.inproc_key_exists {
            reg_delete_tree(HKEY_LOCAL_MACHINE, &inproc_path)?;
        } else {
            match &prior.inproc_default {
                Some(value) => reg_set_sz(HKEY_LOCAL_MACHINE, &inproc_path, "", value)?,
                None => reg_delete_value(HKEY_LOCAL_MACHINE, &inproc_path, "")?,
            }
            match &prior.threading_model {
                Some(value) => {
                    reg_set_sz(HKEY_LOCAL_MACHINE, &inproc_path, "ThreadingModel", value)?;
                }
                None => {
                    reg_delete_value(HKEY_LOCAL_MACHINE, &inproc_path, "ThreadingModel")?;
                }
            }
        }
    }
    if !prior.audio_engine_key_exists {
        reg_delete_tree(HKEY_LOCAL_MACHINE, &audio_path)?;
    } else {
        for name in COM_AUDIO_ENGINE_VALUE_NAMES {
            match prior.audio_engine_values.get(name).cloned().flatten() {
                Some(data) => {
                    let (kind, bytes) = reg_data_bytes(&data);
                    reg_set_bytes(HKEY_LOCAL_MACHINE, &audio_path, name, kind, &bytes)?;
                }
                None => reg_delete_value(HKEY_LOCAL_MACHINE, &audio_path, name)?,
            }
        }
    }
    Ok(())
}

fn remove_com_for(clsid: &str) -> Result<(), OsError> {
    let audio_path = format!(r"{AUDIO_ENGINE_ROOT}\{clsid}");
    let clsid_path = format!(r"{CLSID_ROOT}\{clsid}");
    reg_delete_tree(HKEY_LOCAL_MACHINE, &audio_path)?;
    reg_delete_tree(HKEY_LOCAL_MACHINE, &clsid_path)?;
    Ok(())
}

fn ensure_context_keys_at(base: &str, sid: &str) -> Result<ContextResult, OsError> {
    if sid.is_empty()
        || sid.len() > 184
        || !sid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(OsError::new("ensure_capture_context_keys(sid)", 87));
    }
    enable_backup_restore_privileges()?;
    let existed = backup_key_exists(base);
    let user_sddl = format!("D:P(A;;KA;;;SY)(A;;KA;;;BA)(A;;0x0002001b;;;{sid})(A;;KR;;;LS)");
    let volatile_sddl = format!("D:P(A;;KA;;;SY)(A;;KA;;;BA)(A;;KR;;;{sid})(A;;0x0002001b;;;LS)");
    let mut changed = false;
    changed |= ensure_backup_key(base, &user_sddl)?;
    changed |= ensure_backup_key(&format!(r"{base}\Default"), &user_sddl)?;
    changed |= ensure_backup_key(&format!(r"{base}\User"), &user_sddl)?;
    changed |= ensure_backup_key(&format!(r"{base}\Volatile"), &volatile_sddl)?;
    Ok(ContextResult { existed, changed })
}

fn bstr_variant(text: &str) -> VARIANT {
    let bstr = windows_core::BSTR::from(text);
    let mut variant = VARIANT::default();
    // The union assignment is safe here: `variant` starts zeroed and we fill the BSTR field; the
    // caller clears it with `clear_variant` (VariantClear) so the BSTR is freed exactly once.
    variant.Anonymous.Anonymous = std::mem::ManuallyDrop::new(VARIANT_0_0 {
        vt: VT_BSTR,
        wReserved1: 0,
        wReserved2: 0,
        wReserved3: 0,
        Anonymous: VARIANT_0_0_0 {
            bstrVal: std::mem::ManuallyDrop::new(bstr),
        },
    });
    variant
}

fn clear_variant(mut variant: VARIANT) {
    // SAFETY: `variant` was built by `bstr_variant`; VariantClear frees its BSTR.
    let _ = unsafe { VariantClear(&raw mut variant) };
}

fn task_service() -> Result<(ITaskService, ITaskFolder), OsError> {
    let service: ITaskService =
        unsafe { CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER) }
            .map_err(|error| OsError::new("ITaskService", code_of(&error)))?;
    let empty = VARIANT::default();
    // SAFETY: empty variants mean the local machine and the current user; all live for the call.
    unsafe { service.Connect(&empty, &empty, &empty, &empty) }
        .map_err(|error| OsError::new("ITaskService::Connect", code_of(&error)))?;
    let folder = unsafe { service.GetFolder(&windows_core::BSTR::from("\\")) }
        .map_err(|error| OsError::new("ITaskFolder(\\", code_of(&error)))?;
    Ok((service, folder))
}

fn run_task_c(console_sid: &str) -> Result<(), OsError> {
    let exe = apo_folder()?.join(APO_SETUP_EXE);
    let exe_text = exe.to_string_lossy();
    let xml = crate::capture::engine_repair_task_xml(&exe_text, console_sid)
        .map_err(|error| OsError::new("engine repair task xml", error.code))?;
    let sddl = crate::capture::engine_repair_task_sddl(console_sid)
        .map_err(|error| OsError::new("engine repair task sddl", error.code))?;
    register_task(ENGINE_REPAIR_TASK_NAME, &xml, &sddl)
}

/// Create or replace the SYSTEM task `name` in the scheduler's root folder with the definition
/// `xml` and the security descriptor `sddl` (both made of compiled-in text and known folders).
fn register_task(name: &str, xml: &str, sddl: &str) -> Result<(), OsError> {
    let _apartment = Apartment::enter();
    let (_service, folder) = task_service()?;
    let path = windows_core::BSTR::from(format!("\\{name}"));
    let xml = windows_core::BSTR::from(xml);
    let empty = VARIANT::default();
    let sddl = bstr_variant(sddl);
    // SAFETY: all BSTRs and variants are live for the call; RegisterTask copies what it needs.
    let registered: windows_core::Result<IRegisteredTask> = unsafe {
        folder.RegisterTask(
            &path,
            &xml,
            TASK_CREATE_OR_UPDATE.0,
            &empty,
            &empty,
            TASK_LOGON_SERVICE_ACCOUNT,
            &sddl,
        )
    };
    clear_variant(sddl);
    registered
        .map(|_| ())
        .map_err(|error| OsError::new("RegisterTask", code_of(&error)))
}

fn wake_task_c_registered() -> bool {
    let _apartment = Apartment::enter();
    let Ok((_service, folder)) = task_service() else {
        eprintln!("capture task wake: Task Scheduler service is not reachable");
        return false;
    };
    let name = windows_core::BSTR::from(ENGINE_REPAIR_TASK_NAME);
    let task = match unsafe { folder.GetTask(&name) } {
        Ok(task) => task,
        Err(error) => {
            eprintln!(
                "capture task wake: the task could not be opened ({error}); the periodic run stays the fallback"
            );
            return false;
        }
    };
    let empty = VARIANT::default();
    match unsafe { task.Run(&empty) } {
        Ok(_) => true,
        Err(error) => {
            eprintln!(
                "capture task wake: the task could not be run ({error}); the periodic run stays the fallback"
            );
            false
        }
    }
}

// -------------------------------------------------------------------------------------------------
// The real Os
// -------------------------------------------------------------------------------------------------

/// The real system behind the helper. `lock` holds the APO single-run lock after `begin_change`.
#[derive(Default)]
pub struct WindowsOs {
    lock: Option<Held<Namespace, ApoMutex>>,
}

impl WindowsOs {
    /// A fresh view; nothing opened yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl Os for WindowsOs {
    fn host_facts(&mut self) -> Result<HostFacts, OsError> {
        let windows_build = reg_read_sz(
            HKEY_LOCAL_MACHINE,
            CURRENT_VERSION_KEY,
            "CurrentBuildNumber",
        )
        .and_then(|text| text.trim().parse::<u32>().ok());
        let arch = native_arch();
        let sac_enforcing = reg_read_dword(
            HKEY_LOCAL_MACHINE,
            SAC_KEY,
            "VerifiedAndReputablePolicyState",
        ) == Some(1);
        let program_files = crossfx_hardening::place::program_files()
            .map_err(|_| OsError::new("SHGetKnownFolderPath", 5))?;
        let original_fxsound_installed = match std::fs::metadata(program_files.join("FxSound LLC"))
        {
            Ok(meta) => meta.is_dir(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(_) => true,
        };
        let original_fxsound_running = fxsound_process_running();
        let now = now_filetime();
        let ticks_ms = unsafe { GetTickCount64() };
        let boot_marker = now.saturating_sub(ticks_ms.saturating_mul(10_000));
        Ok(HostFacts {
            windows_build,
            native_arch: arch,
            sac_enforcing,
            program_files,
            console_user_sid: console_user_sid(),
            original_fxsound_installed,
            original_fxsound_running,
            boot_marker,
        })
    }

    fn audiosrv_status(&mut self) -> Result<AudiosrvStatus, OsError> {
        query_audiosrv()
    }

    fn dll_status(&mut self, path: &Path) -> Result<DllStatus, OsError> {
        let arch = native_arch();
        let final_exists = file_exists(path);
        let final_pe_ok = if final_exists {
            read_pe_ok(path, arch)?
        } else {
            false
        };
        let staged = PathBuf::from(format!("{}.new", path.to_string_lossy()));
        let staged_exists = file_exists(&staged);
        let staged_pe_ok = if staged_exists {
            read_pe_ok(&staged, arch)?
        } else {
            false
        };
        Ok(DllStatus {
            final_exists,
            final_pe_ok,
            staged_exists,
            staged_pe_ok,
        })
    }

    fn list_endpoints(&mut self) -> Result<Vec<EndpointSnapshot>, OsError> {
        let guids = reg_enum_subkeys(HKEY_LOCAL_MACHINE, RENDER_ROOT)
            .map_err(|code| OsError::new("RegEnumKeyExW(Render)", code))?;
        let mut out = Vec::new();
        for guid in guids {
            if !decide::is_braced_guid(&guid) {
                continue;
            }
            if let Some(ep) = read_endpoint_inner(&guid)? {
                out.push(ep);
            }
        }
        Ok(out)
    }

    fn read_endpoint(&mut self, guid: &str) -> Result<Option<EndpointSnapshot>, OsError> {
        read_endpoint_inner(guid)
    }

    fn machine_clsid_registered(&mut self, clsid: &str) -> bool {
        if !decide::is_braced_guid(clsid) {
            return false;
        }
        let path = format!(r"{CLSID_ROOT}\{clsid}\InprocServer32");
        matches!(reg_key_exists(HKEY_LOCAL_MACHINE, &path), Ok(true))
    }

    fn read_com_state(&mut self) -> Result<ComState, OsError> {
        let clsid_path = format!(r"{CLSID_ROOT}\{CLSID}");
        let inproc_path = format!(r"{CLSID_ROOT}\{CLSID}\InprocServer32");
        let audio_path = format!(r"{AUDIO_ENGINE_ROOT}\{CLSID}");
        let clsid_key_exists = reg_key_exists(HKEY_LOCAL_MACHINE, &clsid_path)
            .map_err(|code| OsError::new("RegOpenKeyExW(CLSID)", code))?;
        let inproc_key_exists = if clsid_key_exists {
            reg_key_exists(HKEY_LOCAL_MACHINE, &inproc_path)
                .map_err(|code| OsError::new("RegOpenKeyExW(InprocServer32)", code))?
        } else {
            false
        };
        let audio_engine_key_exists = reg_key_exists(HKEY_LOCAL_MACHINE, &audio_path)
            .map_err(|code| OsError::new("RegOpenKeyExW(AudioProcessingObjects)", code))?;
        let clsid_default = reg_read_sz(HKEY_LOCAL_MACHINE, &clsid_path, "");
        let inproc_default = reg_read_sz(HKEY_LOCAL_MACHINE, &inproc_path, "");
        let threading_model = reg_read_sz(HKEY_LOCAL_MACHINE, &inproc_path, "ThreadingModel");
        let mut audio_engine_values = BTreeMap::new();
        for name in COM_AUDIO_ENGINE_VALUE_NAMES {
            let value = if audio_engine_key_exists {
                reg_get_raw(HKEY_LOCAL_MACHINE, &audio_path, name)
                    .map(|(kind, bytes)| decode_reg_data(kind, &bytes))
            } else {
                None
            };
            audio_engine_values.insert(name.to_owned(), value);
        }
        Ok(ComState {
            clsid_key_exists,
            clsid_default,
            inproc_key_exists,
            inproc_default,
            threading_model,
            audio_engine_key_exists,
            audio_engine_values,
        })
    }

    fn saved_audio_mode(&mut self) -> Option<String> {
        let sid = console_user_sid()?;
        if !sid.starts_with("S-1-") {
            return None;
        }
        let path = format!(r"{sid}\{MODE_KEY_SUFFIX}");
        reg_read_sz(HKEY_USERS, &path, decide::SAVED_AUDIO_MODE_VALUE)
    }

    fn active_render_sessions(&mut self, guids: &[String]) -> bool {
        active_sessions_on(guids, "{0.0.0.00000000}")
    }

    fn active_capture_sessions(&mut self, guids: &[String]) -> bool {
        active_sessions_on(guids, "{0.0.1.00000000}")
    }

    fn now_filetime(&mut self) -> u64 {
        now_filetime()
    }

    fn new_run_id(&mut self) -> String {
        // Time + pid fallback; CoCreateGuid below is the primary source. Both are ASCII hex and
        // hyphens, the run id shape the CLI accepts.
        match unsafe { windows::Win32::System::Com::CoCreateGuid() } {
            Ok(guid) => format!(
                "{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
                guid.data1,
                guid.data2,
                guid.data3,
                guid.data4[0],
                guid.data4[1],
                guid.data4[2],
                guid.data4[3],
                guid.data4[4],
                guid.data4[5],
                guid.data4[6],
                guid.data4[7]
            ),
            Err(_) => format!("{:016X}-{:08X}", now_filetime(), unsafe {
                GetCurrentProcessId()
            }),
        }
    }

    fn journal_present(&mut self) -> bool {
        // Never reads the admin-only value; a standard user's access denied simply answers false.
        matches!(
            reg_key_exists(HKEY_LOCAL_MACHINE, APO_JOURNAL_KEY),
            Ok(true)
        )
    }

    fn read_state(&mut self) -> Result<Option<EngineState>, OsError> {
        let Some(handle) = reg_open(HKEY_LOCAL_MACHINE, APO_STATE_KEY, KEY_QUERY_VALUE)
            .map_err(|code| OsError::new("RegOpenKeyExW(EngineState)", code))?
        else {
            return Ok(None);
        };
        let state = read_state_handle(handle);
        unsafe {
            let _ = RegCloseKey(handle);
        }
        Ok(Some(state))
    }

    fn read_journal(&mut self) -> Result<JournalRead, OsError> {
        let Some(handle) = reg_open(HKEY_LOCAL_MACHINE, APO_JOURNAL_KEY, KEY_QUERY_VALUE)
            .map_err(|code| OsError::new("RegOpenKeyExW(journal)", code))?
        else {
            return Ok(JournalRead::Absent);
        };
        let value = query_value_handle(handle, JOURNAL_VALUE);
        unsafe {
            let _ = RegCloseKey(handle);
        }
        match value {
            Ok(None) => Ok(JournalRead::Absent),
            Ok(Some((kind, bytes))) => {
                if kind != REG_SZ.0 {
                    return Ok(JournalRead::Tampered);
                }
                let Some(text) = decode_sz(&bytes) else {
                    return Ok(JournalRead::Tampered);
                };
                match serde_json::from_str::<Journal>(&text) {
                    Ok(journal) if journal.schema == JOURNAL_SCHEMA => {
                        Ok(JournalRead::Present(journal))
                    }
                    _ => Ok(JournalRead::Tampered),
                }
            }
            Err(_) => Ok(JournalRead::Tampered),
        }
    }

    fn begin_change(&mut self, remaining: Duration) -> Result<(), Refusal> {
        crossfx_hardening::elevation::require_elevated()?;
        let _image = crossfx_hardening::place::check_place(decide::HELPER_NAME)?;
        if self.lock.is_none() {
            let mut os = ApoLockOs::default();
            let held = lock::acquire(&mut os, LockName::FxvadTransaction, remaining)?;
            if held.was_abandoned() {
                println!(
                    "the previous APO helper run ended without releasing its lock; the journal decides"
                );
            }
            self.lock = Some(held);
        }
        Ok(())
    }

    fn finalize_dll(&mut self, path: &Path) -> Result<DllFinalize, OsError> {
        let arch = native_arch();
        let staged = PathBuf::from(format!("{}.new", path.to_string_lossy()));
        let old = PathBuf::from(format!("{}.old", path.to_string_lossy()));
        if file_exists(&staged) {
            if !read_pe_ok(&staged, arch)? {
                return Ok(DllFinalize::WrongPe);
            }
            if file_exists(path) {
                clear_old_dll(&old)?;
                std::fs::rename(path, &old).map_err(|error| {
                    OsError::new(
                        "rename(old)",
                        error.raw_os_error().unwrap_or(5).cast_unsigned(),
                    )
                })?;
            }
            if let Err(error) = std::fs::rename(&staged, path) {
                // Try to put the old file back.
                if file_exists(&old) {
                    let _ = std::fs::rename(&old, path);
                }
                return Err(OsError::new(
                    "rename(new)",
                    error.raw_os_error().unwrap_or(5).cast_unsigned(),
                ));
            }
            if !read_pe_ok(path, arch)? {
                return Ok(DllFinalize::WrongPe);
            }
            return Ok(DllFinalize::Replaced);
        }
        if !file_exists(path) {
            return Ok(DllFinalize::Missing);
        }
        if !read_pe_ok(path, arch)? {
            return Ok(DllFinalize::WrongPe);
        }
        Ok(DllFinalize::Ready)
    }

    fn write_state(&mut self, state: &EngineState) -> Result<(), OsError> {
        let mut key = ProtectedKey::open(APO_STATE_KEY, journal::RECORD_ACCESS)
            .map_err(|error| journal_error("ProtectedKey::open(EngineState)", error))?;
        let values = [
            ("Registered", RegValue::Dword(u32::from(state.registered))),
            ("RegisteredBy", RegValue::Sz(state.registered_by.clone())),
            ("Version", RegValue::Sz(state.version.clone())),
            ("At", RegValue::Qword(state.at)),
            (
                "RestartPending",
                RegValue::Dword(u32::from(state.restart_pending)),
            ),
            (
                "RemovedByUser",
                RegValue::Dword(u32::from(state.removed_by_user)),
            ),
            ("AudiosrvPid", RegValue::Dword(state.audiosrv_pid)),
            ("BootId", RegValue::Qword(state.boot_id)),
            ("LastOutcome", RegValue::Sz(state.last_outcome.clone())),
            ("LastError", RegValue::Sz(state.last_error.clone())),
            (
                "CaptureRestartPending",
                RegValue::Dword(u32::from(state.capture_restart_pending)),
            ),
            (
                "CaptureAudiosrvPid",
                RegValue::Dword(state.capture_audiosrv_pid),
            ),
            ("CaptureBootId", RegValue::Qword(state.capture_boot_id)),
            (
                "PendingRemoval",
                RegValue::Dword(u32::from(state.pending_removal)),
            ),
            (
                "PendingRemoveFiles",
                RegValue::Dword(u32::from(state.pending_remove_files)),
            ),
        ];
        for (name, value) in &values {
            key.write(name, value)
                .map_err(|error| journal_error("RegSetValueExW(EngineState)", error))?;
        }
        key.flush()
            .map_err(|error| journal_error("RegFlushKey(EngineState)", error))
    }

    fn delete_state(&mut self) -> Result<(), OsError> {
        ProtectedKey::delete_key(APO_STATE_KEY)
            .map_err(|error| journal_error("delete EngineState", error))
    }

    fn write_journal(&mut self, journal: &Journal) -> Result<(), OsError> {
        let json = serde_json::to_string(journal)
            .map_err(|_| OsError::new("serde_json::to_string(journal)", 0))?;
        write_protected_text(APO_JOURNAL_KEY, journal::ADMIN_ONLY, JOURNAL_VALUE, json)
    }

    fn delete_journal(&mut self) -> Result<(), OsError> {
        ProtectedKey::delete_key(APO_JOURNAL_KEY)
            .map_err(|error| journal_error("delete journal", error))
    }

    fn write_com(&mut self, dll_path: &str) -> Result<(), OsError> {
        let desired = desired_com_state(dll_path);
        let clsid_path = format!(r"{CLSID_ROOT}\{CLSID}");
        let inproc_path = format!(r"{CLSID_ROOT}\{CLSID}\InprocServer32");
        let audio_path = format!(r"{AUDIO_ENGINE_ROOT}\{CLSID}");
        reg_set_sz(
            HKEY_LOCAL_MACHINE,
            &clsid_path,
            "",
            desired.clsid_default.as_deref().unwrap_or_default(),
        )?;
        reg_set_sz(
            HKEY_LOCAL_MACHINE,
            &inproc_path,
            "",
            desired.inproc_default.as_deref().unwrap_or(dll_path),
        )?;
        reg_set_sz(
            HKEY_LOCAL_MACHINE,
            &inproc_path,
            "ThreadingModel",
            desired.threading_model.as_deref().unwrap_or_default(),
        )?;
        for name in COM_AUDIO_ENGINE_VALUE_NAMES {
            if let Some(Some(value)) = desired.audio_engine_values.get(name) {
                let (kind, bytes) = reg_data_bytes(value);
                reg_set_bytes(HKEY_LOCAL_MACHINE, &audio_path, name, kind, &bytes)?;
            }
        }
        Ok(())
    }

    fn restore_com_state(&mut self, prior: &ComState) -> Result<(), OsError> {
        let clsid_path = format!(r"{CLSID_ROOT}\{CLSID}");
        let inproc_path = format!(r"{CLSID_ROOT}\{CLSID}\InprocServer32");
        let audio_path = format!(r"{AUDIO_ENGINE_ROOT}\{CLSID}");
        if !prior.clsid_key_exists {
            reg_delete_tree(HKEY_LOCAL_MACHINE, &clsid_path)?;
        } else {
            match &prior.clsid_default {
                Some(value) => reg_set_sz(HKEY_LOCAL_MACHINE, &clsid_path, "", value)?,
                None => reg_delete_value(HKEY_LOCAL_MACHINE, &clsid_path, "")?,
            }
        }
        let clsid_still = reg_key_exists(HKEY_LOCAL_MACHINE, &clsid_path).unwrap_or(true);
        if clsid_still {
            if !prior.inproc_key_exists {
                reg_delete_tree(HKEY_LOCAL_MACHINE, &inproc_path)?;
            } else {
                match &prior.inproc_default {
                    Some(value) => reg_set_sz(HKEY_LOCAL_MACHINE, &inproc_path, "", value)?,
                    None => reg_delete_value(HKEY_LOCAL_MACHINE, &inproc_path, "")?,
                }
                match &prior.threading_model {
                    Some(value) => {
                        reg_set_sz(HKEY_LOCAL_MACHINE, &inproc_path, "ThreadingModel", value)?;
                    }
                    None => {
                        reg_delete_value(HKEY_LOCAL_MACHINE, &inproc_path, "ThreadingModel")?;
                    }
                }
            }
        }
        if !prior.audio_engine_key_exists {
            reg_delete_tree(HKEY_LOCAL_MACHINE, &audio_path)?;
        } else {
            for name in COM_AUDIO_ENGINE_VALUE_NAMES {
                match prior.audio_engine_values.get(name).cloned().flatten() {
                    Some(data) => {
                        let (kind, bytes) = reg_data_bytes(&data);
                        reg_set_bytes(HKEY_LOCAL_MACHINE, &audio_path, name, kind, &bytes)?;
                    }
                    None => reg_delete_value(HKEY_LOCAL_MACHINE, &audio_path, name)?,
                }
            }
        }
        Ok(())
    }

    fn remove_com(&mut self) -> Result<(), OsError> {
        let audio_path = format!(r"{AUDIO_ENGINE_ROOT}\{CLSID}");
        let clsid_path = format!(r"{CLSID_ROOT}\{CLSID}");
        reg_delete_tree(HKEY_LOCAL_MACHINE, &audio_path)?;
        reg_delete_tree(HKEY_LOCAL_MACHINE, &clsid_path)?;
        Ok(())
    }

    fn set_composite(&mut self, guid: &str, values: &[String]) -> Result<(), OsError> {
        if !decide::is_braced_guid(guid) {
            return Err(OsError::new("set_composite(guid)", 87));
        }
        reg_set_multi(
            HKEY_LOCAL_MACHINE,
            &endpoint_fx_path(guid),
            decide::PKEY_COMPOSITE_EFX,
            values,
        )
    }

    fn delete_composite(&mut self, guid: &str) -> Result<(), OsError> {
        if !decide::is_braced_guid(guid) {
            return Err(OsError::new("delete_composite(guid)", 87));
        }
        reg_delete_value(
            HKEY_LOCAL_MACHINE,
            &endpoint_fx_path(guid),
            decide::PKEY_COMPOSITE_EFX,
        )
    }

    fn set_modes(&mut self, guid: &str, values: &[String]) -> Result<(), OsError> {
        if !decide::is_braced_guid(guid) {
            return Err(OsError::new("set_modes(guid)", 87));
        }
        reg_set_multi(
            HKEY_LOCAL_MACHINE,
            &endpoint_fx_path(guid),
            decide::PKEY_EFX_MODES_KEY,
            values,
        )
    }

    fn delete_modes(&mut self, guid: &str) -> Result<(), OsError> {
        if !decide::is_braced_guid(guid) {
            return Err(OsError::new("delete_modes(guid)", 87));
        }
        reg_delete_value(
            HKEY_LOCAL_MACHINE,
            &endpoint_fx_path(guid),
            decide::PKEY_EFX_MODES_KEY,
        )
    }

    fn set_fx_list(&mut self, guid: &str, list: FxList, values: &[String]) -> Result<(), OsError> {
        if !decide::is_braced_guid(guid) {
            return Err(OsError::new("set_fx_list(guid)", 87));
        }
        let key = match list {
            FxList::CompositeEfx => decide::PKEY_COMPOSITE_EFX,
            FxList::SingleEfx => decide::PKEY_SINGLE_EFX,
            FxList::CompositeMfx => decide::PKEY_COMPOSITE_MFX,
            FxList::SingleMfx => decide::PKEY_SINGLE_MFX,
        };
        reg_set_multi(HKEY_LOCAL_MACHINE, &endpoint_fx_path(guid), key, values)
    }

    fn delete_fx_list(&mut self, guid: &str, list: FxList) -> Result<(), OsError> {
        if !decide::is_braced_guid(guid) {
            return Err(OsError::new("delete_fx_list(guid)", 87));
        }
        let key = match list {
            FxList::CompositeEfx => decide::PKEY_COMPOSITE_EFX,
            FxList::SingleEfx => decide::PKEY_SINGLE_EFX,
            FxList::CompositeMfx => decide::PKEY_COMPOSITE_MFX,
            FxList::SingleMfx => decide::PKEY_SINGLE_MFX,
        };
        reg_delete_value(HKEY_LOCAL_MACHINE, &endpoint_fx_path(guid), key)
    }

    fn ensure_context_keys(&mut self, guid: &str, sid: &str) -> Result<ContextResult, OsError> {
        if !decide::is_braced_guid(guid) {
            return Err(OsError::new("ensure_context_keys(guid)", 87));
        }
        if sid.is_empty()
            || sid.len() > 184
            || !sid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(OsError::new("ensure_context_keys(sid)", 87));
        }
        enable_backup_restore_privileges()?;
        let base = format!(r"{}\{}", endpoint_fx_path(guid), APO_CONTEXT_GUID);
        let existed = backup_key_exists(&base);
        let user_sddl = format!("D:P(A;;KA;;;SY)(A;;KA;;;BA)(A;;0x0002001b;;;{sid})(A;;KR;;;LS)");
        let volatile_sddl =
            format!("D:P(A;;KA;;;SY)(A;;KA;;;BA)(A;;KR;;;{sid})(A;;0x0002001b;;;LS)");
        let mut changed = false;
        changed |= ensure_backup_key(&base, &user_sddl)?;
        changed |= ensure_backup_key(&format!(r"{base}\Default"), &user_sddl)?;
        changed |= ensure_backup_key(&format!(r"{base}\User"), &user_sddl)?;
        changed |= ensure_backup_key(&format!(r"{base}\Volatile"), &volatile_sddl)?;
        Ok(ContextResult { existed, changed })
    }

    fn delete_context_keys(&mut self, guid: &str) -> Result<(), OsError> {
        if !decide::is_braced_guid(guid) {
            return Err(OsError::new("delete_context_keys(guid)", 87));
        }
        enable_backup_restore_privileges()?;
        let base = format!(r"{}\{}", endpoint_fx_path(guid), APO_CONTEXT_GUID);
        delete_backup_key(&base)
    }

    fn restart_audiosrv(&mut self) -> Result<AudiosrvStatus, OsError> {
        let (scm, svc) = open_audio_service(
            SERVICE_STOP | SERVICE_START | SERVICE_QUERY_STATUS | SERVICE_ENUMERATE_DEPENDENTS,
        )?;
        // Enumerate active dependent services (SCM requires them stopped before Audiosrv).
        let mut needed = 0_u32;
        let mut count = 0_u32;
        let first = unsafe {
            EnumDependentServicesW(
                svc.0,
                SERVICE_ACTIVE,
                None,
                0,
                &raw mut needed,
                &raw mut count,
            )
        };
        let mut dependents: Vec<String> = Vec::new();
        if let Err(error) = first {
            // ERROR_MORE_DATA (234) / ERROR_INSUFFICIENT_BUFFER (122) with needed > 0 is the
            // normal "buffer too small" answer; any other failure is an error we must not ignore.
            let code = code_of(&error);
            if needed == 0 || (code != 234 && code != 122) {
                return Err(OsError::new("EnumDependentServicesW", code));
            }
        }
        if needed > 0 {
            // u64 words: the entries hold pointers, a byte buffer need not be aligned for them.
            let mut buffer = vec![0_u64; (needed as usize).div_ceil(size_of::<u64>())];
            unsafe {
                EnumDependentServicesW(
                    svc.0,
                    SERVICE_ACTIVE,
                    Some(buffer.as_mut_ptr().cast::<ENUM_SERVICE_STATUSW>()),
                    needed,
                    &raw mut needed,
                    &raw mut count,
                )
            }
            .map_err(|error| os_error("EnumDependentServicesW", &error))?;
            let entries = unsafe {
                std::slice::from_raw_parts(
                    buffer.as_ptr().cast::<ENUM_SERVICE_STATUSW>(),
                    count as usize,
                )
            };
            for entry in entries {
                if let Ok(name) = unsafe { entry.lpServiceName.to_string() } {
                    dependents.push(name);
                }
            }
        }
        // Active dependents stop first and start last; a failure restores what was stopped.
        let mut control = ScmControl {
            scm: &scm,
            open: Vec::new(),
        };
        restart_services(&mut control, AUDIOSRV, &dependents)?;
        let info = service_process_status(svc.0)?;
        Ok(AudiosrvStatus {
            running: info.dwCurrentState == SERVICE_RUNNING,
            pid: info.dwProcessId,
        })
    }

    fn fxvad_outcome(&mut self) -> Result<(Option<u32>, Option<u64>), OsError> {
        let outcome =
            match reg_get_raw_on(HKEY_LOCAL_MACHINE, fxvad::INSTALL_KEY, fxvad::FXVAD_OUTCOME) {
                Err(code) => return Err(OsError::new("RegGetValueW(FxvadOutcome)", code)),
                Ok(None) => None,
                Ok(Some((kind, bytes))) if kind == REG_DWORD.0 && bytes.len() >= 4 => {
                    Some(u32::from_le_bytes(bytes[..4].try_into().unwrap_or([0; 4])))
                }
                Ok(Some(_)) => return Err(OsError::new("FxvadOutcome type", 13)),
            };
        let time = match reg_get_raw_on(
            HKEY_LOCAL_MACHINE,
            fxvad::INSTALL_KEY,
            fxvad::FXVAD_OUTCOME_TIME,
        ) {
            Err(code) => return Err(OsError::new("RegGetValueW(FxvadOutcomeTime)", code)),
            Ok(None) => None,
            Ok(Some((kind, bytes))) if kind == REG_QWORD.0 && bytes.len() >= 8 => {
                Some(u64::from_le_bytes(bytes[..8].try_into().unwrap_or([0; 8])))
            }
            Ok(Some(_)) => return Err(OsError::new("FxvadOutcomeTime type", 13)),
        };
        Ok((outcome, time))
    }

    fn remove_old_dll(&mut self, dll_path: &Path) -> Result<bool, OsError> {
        let old = PathBuf::from(format!("{}.old", dll_path.to_string_lossy()));
        let previous = PathBuf::from(format!("{}.prev", old.to_string_lossy()));
        let mut removed = false;
        for (path, what) in [(&old, "remove(old)"), (&previous, "remove(old.prev)")] {
            match std::fs::remove_file(path) {
                Ok(()) => removed = true,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(OsError::new(
                        what,
                        error.raw_os_error().unwrap_or(5).cast_unsigned(),
                    ));
                }
            }
        }
        Ok(removed)
    }

    fn schedule_finalize_task(&mut self) -> Result<(), OsError> {
        let exe = apo_folder()?.join(APO_SETUP_EXE);
        register_task(
            FINALIZE_TASK_NAME,
            &finalize_task_xml(&exe)?,
            FINALIZE_TASK_SDDL,
        )
    }

    fn delete_finalize_task(&mut self) -> Result<(), OsError> {
        let schtasks = system32_dir()?.join("schtasks.exe");
        let delete = run_hidden(
            &schtasks,
            &["/Delete", "/TN", FINALIZE_TASK_NAME, "/F"],
            "schtasks /Delete",
        )?;
        if delete {
            return Ok(());
        }
        // A missing task is not an error; a task that still exists after /Delete failed is.
        let query = run_hidden(
            &schtasks,
            &["/Query", "/TN", FINALIZE_TASK_NAME],
            "schtasks /Query",
        )?;
        if query {
            Err(OsError::new("schtasks /Delete", 5))
        } else {
            Ok(())
        }
    }

    fn app_installed(&mut self) -> bool {
        apo_folder().map_or(true, |folder| {
            folder
                .join(format!("{BINARY}.exe"))
                .try_exists()
                .unwrap_or(true)
        })
    }

    fn schedule_file_cleanup_after_exit(&mut self) -> Result<(), OsError> {
        let folder = apo_folder()?;
        // Fixed system wrapper: cmd.exe from System32 waits a few seconds (for this process to
        // exit) and deletes the compiled-in APO files; no path or argument comes from the caller.
        let raw = file_cleanup_raw_command(&folder)?;
        let system32 = system32_dir()?;
        let cmd = system32.join("cmd.exe");
        Command::new(&cmd)
            .current_dir(&system32)
            .raw_arg(raw)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
            .spawn()
            .map_err(|error| {
                OsError::new(
                    "spawn(cmd /c file cleanup)",
                    error.raw_os_error().unwrap_or(5).cast_unsigned(),
                )
            })?;
        Ok(())
    }

    fn list_capture_endpoints(
        &mut self,
    ) -> Result<Vec<crate::os::CaptureEndpointSnapshot>, OsError> {
        let guids = reg_enum_subkeys(HKEY_LOCAL_MACHINE, CAPTURE_ROOT)
            .map_err(|code| OsError::new("RegEnumKeyExW(Capture)", code))?;
        let mut out = Vec::new();
        for guid in guids {
            if !decide::is_braced_guid(&guid) {
                continue;
            }
            if let Some(ep) = read_capture_endpoint_inner(&guid)? {
                out.push(ep);
            }
        }
        Ok(out)
    }

    fn read_capture_endpoint(
        &mut self,
        guid: &str,
    ) -> Result<Option<crate::os::CaptureEndpointSnapshot>, OsError> {
        read_capture_endpoint_inner(guid)
    }

    fn read_mic_apo_due(&mut self) -> Option<String> {
        // `None` = absent/unreadable/no console user: path E and task C treat it as no change.
        read_console_mode_value("mic_apo_due")
    }

    fn read_mic_apo_keep(&mut self) -> Option<String> {
        read_console_mode_value("mic_apo_keep")
    }

    fn read_apo_output_due(&mut self) -> Option<String> {
        read_console_mode_value("apo_output_due")
    }

    fn read_setting(
        &mut self,
        flow: Flow,
        guid: &str,
        key: SettingKey,
    ) -> Result<Option<RawValue>, OsError> {
        let path =
            setting_path(flow, guid, key).ok_or(OsError::new("endpoint setting name", 87))?;
        reg_get_raw_on(HKEY_LOCAL_MACHINE, &path, key.value_name())
            .map(|value| value.map(|(kind, bytes)| RawValue { kind, bytes }))
            .map_err(|code| OsError::new("RegQueryValueExW(endpoint setting)", code))
    }

    fn write_setting(
        &mut self,
        flow: Flow,
        guid: &str,
        key: SettingKey,
        value: Option<&RawValue>,
    ) -> Result<(), OsError> {
        let path =
            setting_path(flow, guid, key).ok_or(OsError::new("endpoint setting name", 87))?;
        match reg_key_exists(HKEY_LOCAL_MACHINE, &path) {
            Ok(true) => {}
            Ok(false) => return Err(OsError::new("endpoint setting key", 2)),
            Err(code) => return Err(OsError::new("RegOpenKeyExW(endpoint setting)", code)),
        }
        match value {
            Some(value) => reg_set_bytes(
                HKEY_LOCAL_MACHINE,
                &path,
                key.value_name(),
                REG_VALUE_TYPE(value.kind),
                &value.bytes,
            ),
            None => reg_delete_value(HKEY_LOCAL_MACHINE, &path, key.value_name()),
        }
    }

    fn read_settings_record(&mut self) -> Result<RecordRead, OsError> {
        let value = reg_get_raw_on(
            HKEY_LOCAL_MACHINE,
            settings::RECORD_KEY,
            settings::RECORD_VALUE,
        )
        .map_err(|code| OsError::new("RegQueryValueExW(endpoint settings)", code))?;
        Ok(match value {
            None => RecordRead::Absent,
            Some((kind, bytes)) if kind == REG_SZ.0 => decode_sz(&bytes)
                .and_then(|text| serde_json::from_str(&text).ok())
                .map_or(RecordRead::Unreadable, RecordRead::Present),
            Some(_) => RecordRead::Unreadable,
        })
    }

    fn write_settings_record(&mut self, record: &Record) -> Result<(), OsError> {
        let json = serde_json::to_string(record)
            .map_err(|_| OsError::new("serde_json::to_string(endpoint settings)", 0))?;
        write_protected_text(
            settings::RECORD_KEY,
            journal::RECORD_ACCESS,
            settings::RECORD_VALUE,
            json,
        )
    }

    fn delete_settings_record(&mut self) -> Result<(), OsError> {
        ProtectedKey::delete_key(settings::RECORD_KEY)
            .map_err(|error| journal_error("delete endpoint settings record", error))
    }

    fn read_capture_com_state(&mut self) -> Result<ComState, OsError> {
        read_com_state_for(capture_clsid())
    }

    fn write_capture_com(&mut self, dll_path: &str) -> Result<(), OsError> {
        let desired = crate::os::desired_capture_com_state(dll_path);
        write_com_for(capture_clsid(), dll_path, desired)
    }

    fn restore_capture_com_state(&mut self, prior: &ComState) -> Result<(), OsError> {
        restore_com_for(capture_clsid(), prior)
    }

    fn remove_capture_com(&mut self) -> Result<(), OsError> {
        remove_com_for(capture_clsid())
    }

    fn set_capture_mfx(&mut self, guid: &str, values: &[String]) -> Result<(), OsError> {
        if !decide::is_braced_guid(guid) {
            return Err(OsError::new("set_capture_mfx(guid)", 87));
        }
        reg_set_multi(
            HKEY_LOCAL_MACHINE,
            &capture_fx_path(guid),
            crossfx_core::apo::PKEY_COMPOSITE_MFX,
            values,
        )
    }

    fn delete_capture_mfx(&mut self, guid: &str) -> Result<(), OsError> {
        if !decide::is_braced_guid(guid) {
            return Err(OsError::new("delete_capture_mfx(guid)", 87));
        }
        reg_delete_value(
            HKEY_LOCAL_MACHINE,
            &capture_fx_path(guid),
            crossfx_core::apo::PKEY_COMPOSITE_MFX,
        )
    }

    fn set_capture_modes(&mut self, guid: &str, values: &[String]) -> Result<(), OsError> {
        if !decide::is_braced_guid(guid) {
            return Err(OsError::new("set_capture_modes(guid)", 87));
        }
        reg_set_multi(
            HKEY_LOCAL_MACHINE,
            &capture_fx_path(guid),
            crossfx_core::apo::PKEY_CAPTURE_MFX_MODES,
            values,
        )
    }

    fn delete_capture_modes(&mut self, guid: &str) -> Result<(), OsError> {
        if !decide::is_braced_guid(guid) {
            return Err(OsError::new("delete_capture_modes(guid)", 87));
        }
        reg_delete_value(
            HKEY_LOCAL_MACHINE,
            &capture_fx_path(guid),
            crossfx_core::apo::PKEY_CAPTURE_MFX_MODES,
        )
    }

    fn ensure_capture_context_keys(
        &mut self,
        guid: &str,
        sid: &str,
    ) -> Result<ContextResult, OsError> {
        if !decide::is_braced_guid(guid) {
            return Err(OsError::new("ensure_capture_context_keys(guid)", 87));
        }
        let base = format!(r"{}\{}", capture_fx_path(guid), APO_CONTEXT_GUID);
        ensure_context_keys_at(&base, sid)
    }

    fn delete_capture_context_keys(&mut self, guid: &str) -> Result<(), OsError> {
        if !decide::is_braced_guid(guid) {
            return Err(OsError::new("delete_capture_context_keys(guid)", 87));
        }
        enable_backup_restore_privileges()?;
        let base = format!(r"{}\{}", capture_fx_path(guid), APO_CONTEXT_GUID);
        delete_backup_key(&base)
    }

    fn install_engine_repair_task(&mut self, console_sid: &str) -> Result<(), OsError> {
        run_task_c(console_sid)
    }

    fn delete_engine_repair_task(&mut self) -> Result<bool, OsError> {
        let schtasks = system32_dir()?.join("schtasks.exe");
        let delete = run_hidden(
            &schtasks,
            &["/Delete", "/TN", ENGINE_REPAIR_TASK_NAME, "/F"],
            "schtasks /Delete(CrossFX Engine Repair)",
        )?;
        if delete {
            return Ok(true);
        }
        let query = run_hidden(
            &schtasks,
            &["/Query", "/TN", ENGINE_REPAIR_TASK_NAME],
            "schtasks /Query(CrossFX Engine Repair)",
        )?;
        if query {
            Err(OsError::new("schtasks /Delete(CrossFX Engine Repair)", 5))
        } else {
            Ok(false)
        }
    }

    fn wake_engine_repair_task(&mut self) -> bool {
        wake_task_c_registered()
    }
}

/// The finalizer task's security descriptor: SYSTEM and Administrators, nobody else.
const FINALIZE_TASK_SDDL: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)";

/// The definition of the scheduled finalizer: at Windows start, as SYSTEM, the compiled-in helper
/// path with the literal verb `finalize`. The path comes only from the known-folder API plus
/// compiled-in names; quotes, CR and LF are refused (no command-line injection). Defined in XML
/// because `schtasks /Create` cannot say that it also runs on battery: its default would put the
/// end of a removal off until a start with the charger connected.
fn finalize_task_xml(exe: &Path) -> Result<String, OsError> {
    let text = exe.to_string_lossy();
    if text.is_empty()
        || text
            .chars()
            .any(|c| matches!(c, '"' | '\r' | '\n') || c.is_control())
    {
        return Err(OsError::new("finalize task path", 87));
    }
    let exe = crate::capture::xml_escape(&text);
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>CrossFX</Author>
    <Description>Finishes the removal of the CrossFX audio effect after a Windows restart.</Description>
  </RegistrationInfo>
  <Triggers>
    <BootTrigger>
      <Enabled>true</Enabled>
    </BootTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>S-1-5-18</UserId>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <Enabled>true</Enabled>
    <ExecutionTimeLimit>PT10M</ExecutionTimeLimit>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>finalize</Arguments>
    </Exec>
  </Actions>
</Task>"#
    ))
}

fn clear_old_dll(old: &Path) -> Result<(), OsError> {
    clear_old_dll_with(old, &|path| std::fs::remove_file(path))
}

fn clear_old_dll_with(
    old: &Path,
    remove: &dyn Fn(&Path) -> std::io::Result<()>,
) -> Result<(), OsError> {
    if !file_exists(old) {
        return Ok(());
    }
    match remove(old) {
        Ok(()) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => {}
    }
    // A previous DLL still mapped in audiodg cannot be deleted, but Windows allows it to be
    // renamed; free the `.old` name so the replacement can keep its normal backup name. After
    // the Audiosrv restart both are unlocked; an earlier `.prev` is removed before reusing it.
    let previous = PathBuf::from(format!("{}.prev", old.to_string_lossy()));
    if file_exists(&previous) {
        match remove(&previous) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(OsError::new(
                    "remove(old.prev)",
                    error.raw_os_error().unwrap_or(5).cast_unsigned(),
                ));
            }
        }
    }
    std::fs::rename(old, &previous).map_err(|error| {
        OsError::new(
            "rename(old.prev)",
            error.raw_os_error().unwrap_or(5).cast_unsigned(),
        )
    })
}

/// The fixed `cmd.exe` raw command for the post-exit file cleanup: wait briefly with `ping.exe`
/// from System32, then `del /f /q` the fixed APO files in `folder` (helper, DLL, staged `.new`,
/// previous `.old` and `.old.prev`). The folder is known-folder + compiled-in name; quotes and
/// cmd metacharacters are refused so the fixed wrapper cannot be injected into.
fn file_cleanup_raw_command(folder: &Path) -> Result<String, OsError> {
    let text = folder.to_string_lossy();
    if text.is_empty()
        || text.chars().any(|c| {
            matches!(
                c,
                '"' | '\r' | '\n' | '&' | '|' | '<' | '>' | '^' | '%' | '!'
            ) || c.is_control()
        })
    {
        return Err(OsError::new("file cleanup path", 87));
    }
    let files = [
        folder.join(APO_SETUP_EXE),
        folder.join(APO_DLL_NAME),
        folder.join("crossfx_apo.dll.new"),
        folder.join("crossfx_apo.dll.old"),
        folder.join("crossfx_apo.dll.old.prev"),
    ];
    let quoted: Vec<String> = files
        .iter()
        .map(|path| format!("\"{}\"", path.to_string_lossy()))
        .collect();
    Ok(format!(
        "/d /s /c ping -n 4 127.0.0.1 >nul & del /f /q {}",
        quoted.join(" ")
    ))
}

fn system32_dir() -> Result<PathBuf, OsError> {
    let mut buffer = [0_u16; 260];
    // SAFETY: a writable buffer of the given length; the call does not write beyond it.
    let length = usize::try_from(unsafe { GetSystemDirectoryW(Some(&mut buffer)) }).unwrap_or(0);
    if length == 0 || length >= buffer.len() {
        return Err(OsError::new("GetSystemDirectoryW", 0));
    }
    Ok(PathBuf::from(String::from_utf16_lossy(&buffer[..length])))
}

fn apo_folder() -> Result<PathBuf, OsError> {
    crossfx_hardening::place::program_files()
        .map(|program_files| program_files.join(decide::INSTALL_FOLDER))
        .map_err(|_| OsError::new("SHGetKnownFolderPath", 5))
}

fn run_hidden(program: &Path, args: &[&str], call: &'static str) -> Result<bool, OsError> {
    let output = Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|error| OsError::new(call, error.raw_os_error().unwrap_or(5).cast_unsigned()))?;
    Ok(output.status.success())
}

// -------------------------------------------------------------------------------------------------
// Watchdog / emergency output
// -------------------------------------------------------------------------------------------------

/// One line on standard output without the standard library's stdout lock: the watchdog's
/// message, written while the main thread may be stuck anywhere.
pub fn emergency_line(text: &str) {
    use std::io::Write as _;
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _};
    let handle = std::io::stdout().as_raw_handle();
    if handle.is_null() {
        return;
    }
    let mut file = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_handle(handle) });
    let _ = file.write_all(format!("{text}\r\n").as_bytes());
}

/// End this process at once with `code`: `TerminateProcess` on itself, which runs no DLL's
/// `DLL_PROCESS_DETACH` and takes no loader lock (the watchdog's action).
pub fn terminate_now(code: u32) -> ! {
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), code) };
    std::process::abort()
}

/// Whether a process in session `current` can observe the active console user's audio sessions
/// through `IAudioSessionManager2` (SEC-A4): only when both session queries succeeded, the
/// console session is a real user session (not 0/`0xFFFFFFFF`), and the current process is in
/// that session. Anything else is fail-closed (the caller treats the restart as blocked).
#[must_use]
/// Whether an endpoint may be playing or recording, from its `IMMDevice::GetState` (`state`) and a
/// look at its sessions (`sessions`: is one active). The APO's lists and the journal also name
/// endpoints that are unplugged, disabled or gone; those cannot have an active session, and
/// Windows answers a session query on them with an error (`AUDCLNT_E_DEVICE_INVALIDATED` and
/// others), which must not read as "sound is playing" and block the restart for good. Everything
/// unknown about an endpoint that is there still counts as active (fail closed); when the query
/// fails, the state is asked again, for the device may have just been unplugged.
fn endpoint_may_be_in_use(
    state: &dyn Fn() -> Result<DEVICE_STATE, OsError>,
    sessions: &dyn Fn() -> Result<bool, OsError>,
) -> bool {
    let present = || state().map_or(true, |state| state == DEVICE_STATE_ACTIVE);
    present() && sessions().unwrap_or_else(|_| present())
}

/// Whether one of the device's audio sessions is active.
fn has_active_session(device: &IMMDevice) -> Result<bool, OsError> {
    // SAFETY: plain calls on interfaces that live for the whole function.
    unsafe {
        let manager: IAudioSessionManager2 = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|error| os_error("Activate(IAudioSessionManager2)", &error))?;
        let sessions = manager
            .GetSessionEnumerator()
            .map_err(|error| os_error("GetSessionEnumerator", &error))?;
        let count = sessions
            .GetCount()
            .map_err(|error| os_error("IAudioSessionEnumerator::GetCount", &error))?;
        for index in 0..count {
            let state = sessions
                .GetSession(index)
                .and_then(|control| control.GetState())
                .map_err(|error| os_error("IAudioSessionControl::GetState", &error))?;
            if state == AudioSessionStateActive {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Whether any endpoint `guids` in `prefix` (`{0.0.0.00000000}` render or `{0.0.1.00000000}`
/// capture) has an active session, or the check cannot be made (fail closed).
fn active_sessions_on(guids: &[String], prefix: &str) -> bool {
    if guids.is_empty() {
        return true;
    }
    let current = {
        let mut session = 0_u32;
        // SAFETY: a plain query with a local out-pointer.
        match unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &raw mut session) } {
            Ok(()) => Some(session),
            Err(_) => None,
        }
    };
    let console = {
        // SAFETY: a plain query.
        let session = unsafe { WTSGetActiveConsoleSessionId() };
        (session != u32::MAX).then_some(session)
    };
    if !sessions_can_observe(current, console) {
        return true;
    }
    let enumerator: IMMDeviceEnumerator =
        match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
            Ok(enumerator) => enumerator,
            Err(_) => return true,
        };
    for guid in guids {
        if !decide::is_braced_guid(guid) {
            return true;
        }
        let device_id = wide(&format!("{prefix}.{guid}"));
        let device = match unsafe { enumerator.GetDevice(PCWSTR(device_id.as_ptr())) } {
            Ok(device) => device,
            // The endpoint no longer exists (only the journal still names it): nothing to play on.
            Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => continue,
            Err(_) => return true,
        };
        let state = || {
            unsafe { device.GetState() }.map_err(|error| os_error("IMMDevice::GetState", &error))
        };
        if endpoint_may_be_in_use(&state, &|| has_active_session(&device)) {
            return true;
        }
    }
    false
}

pub const fn sessions_can_observe(current: Option<u32>, console: Option<u32>) -> bool {
    match (current, console) {
        (Some(current), Some(console)) => console != 0 && console != u32::MAX && current == console,
        _ => false,
    }
}

/// The thread's COM apartment (the multithreaded one), left when dropped.
pub struct Apartment(bool);

impl Apartment {
    /// Enter it.
    #[must_use]
    pub fn enter() -> Self {
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        FINALIZE_TASK_SDDL, SERVICE_RUNNING, SERVICE_STATUS_CURRENT_STATE, SERVICE_STOP_PENDING,
        SERVICE_STOPPED, ServiceControl, ServiceProbe, clear_old_dll, clear_old_dll_with,
        context_present, endpoint_may_be_in_use, file_cleanup_raw_command, finalize_task_xml,
        may_stop_after, restart_services, sessions_can_observe, settle_service,
        start_until_running,
    };
    use crate::os::{BOOT_MARKER_TOLERANCE, OsError, boot_marker_matches};
    use std::time::Duration;

    #[test]
    fn the_finalizer_task_and_file_cleanup_strings_are_fixed_and_uninjectable() {
        let exe = Path::new(r"C:\Program Files\CrossFX\crossfx-apo-setup.exe");
        let xml = finalize_task_xml(exe).expect("definition");
        for part in [
            r"<Command>C:\Program Files\CrossFX\crossfx-apo-setup.exe</Command>",
            "<Arguments>finalize</Arguments>",
            "<BootTrigger>",
            "<UserId>S-1-5-18</UserId>",
            "<RunLevel>HighestAvailable</RunLevel>",
            // A laptop started on battery finishes the removal as well.
            "<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>",
            "<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>",
            "<StartWhenAvailable>true</StartWhenAvailable>",
        ] {
            assert_eq!(xml.matches(part).count(), 1, "{part}");
        }
        assert_eq!(FINALIZE_TASK_SDDL, "D:P(A;;FA;;;SY)(A;;FA;;;BA)");
        for bad in [
            "C:\\Program Files\\CrossFX\\x\"y.exe",
            "C:\\bad\ncrossfx-apo-setup.exe",
            "C:\\bad\rcrossfx-apo-setup.exe",
            "",
        ] {
            assert!(finalize_task_xml(Path::new(bad)).is_err(), "{bad:?}");
        }
        let folder = Path::new(r"C:\Program Files\CrossFX");
        let raw = file_cleanup_raw_command(folder).expect("raw command");
        assert!(raw.starts_with("/d /s /c ping -n 4 127.0.0.1 >nul & del /f /q "));
        for name in [
            "crossfx-apo-setup.exe",
            "crossfx_apo.dll",
            "crossfx_apo.dll.new",
            "crossfx_apo.dll.old",
            "crossfx_apo.dll.old.prev",
        ] {
            assert!(
                raw.contains(&format!("\"C:\\Program Files\\CrossFX\\{name}\"")),
                "{name}"
            );
        }
        assert!(!raw.contains("crossfx.exe") && !raw.contains("presets"));
        for bad in [
            "C:\\Program Files\\CrossFX&calc.exe",
            "C:\\Program Files\\CrossFX|cmd",
            "C:\\Program Files\\CrossFX^",
            "C:\\Program Files\\CrossFX%TEMP%",
            "C:\\Program Files\\CrossFX!x",
            "C:\\Program Files\\CrossFX\"",
            "C:\\Program Files\\CrossFX\n",
            "",
        ] {
            assert!(file_cleanup_raw_command(Path::new(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_context_key_of_another_users_is_there_and_every_other_error_stays_one() {
        // N6-1: the APO set up for one user, the installer asked by another, not elevated.
        assert_eq!(context_present(Err(5)), Ok(true));
        assert_eq!(context_present(Ok(true)), Ok(true));
        assert_eq!(context_present(Ok(false)), Ok(false));
        assert_eq!(context_present(Err(1018)), Err(1018));
    }

    #[test]
    fn a_locked_previous_dll_is_moved_aside_before_its_name_is_reused() {
        let dir =
            std::env::temp_dir().join(format!("crossfx-apo-clear-old-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let old = dir.join("crossfx_apo.dll.old");
        let previous = dir.join("crossfx_apo.dll.old.prev");
        let locked_remove = |path: &Path| -> std::io::Result<()> {
            if path == old {
                Err(std::io::Error::from_raw_os_error(5))
            } else {
                std::fs::remove_file(path)
            }
        };
        std::fs::write(&old, b"previous").expect("old");
        clear_old_dll_with(&old, &locked_remove).expect("moves the locked old aside");
        assert!(!old.exists(), "the .old name is free");
        assert_eq!(std::fs::read(&previous).expect("moved old"), b"previous");
        // An earlier `.prev` is removed before the name is reused.
        std::fs::write(&old, b"next").expect("next old");
        clear_old_dll_with(&old, &locked_remove).expect("reuses .prev");
        assert_eq!(std::fs::read(&previous).expect("new moved old"), b"next");
        // A normal removable `.old` is deleted and no `.prev` is created.
        std::fs::remove_file(&previous).expect("clear prev");
        std::fs::write(&old, b"plain").expect("plain old");
        clear_old_dll(&old).expect("deletes plain old");
        assert!(!old.exists() && !previous.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn boot_markers_match_within_millisecond_drift_only() {
        let boot = 134_000_000_000_000_000_u64;
        assert!(boot_marker_matches(boot, boot));
        assert!(boot_marker_matches(boot, boot + 1_000_000));
        assert!(boot_marker_matches(boot + BOOT_MARKER_TOLERANCE, boot));
        assert!(boot_marker_matches(boot, boot + BOOT_MARKER_TOLERANCE));
        assert!(!boot_marker_matches(boot, boot + BOOT_MARKER_TOLERANCE + 1));
        assert!(!boot_marker_matches(boot, boot + 10_000_000_000));
    }

    /// Services in memory: which run, which calls fail, and the calls made.
    #[derive(Default)]
    struct FakeServices {
        running: Vec<&'static str>,
        fail: Vec<&'static str>,
        calls: Vec<String>,
    }

    impl FakeServices {
        fn call(&mut self, call: &str, name: &str) -> Result<(), OsError> {
            let call = format!("{call} {name}");
            let failed = self.fail.contains(&call.as_str());
            self.calls.push(call);
            if failed {
                Err(OsError::new("fake", 1460))
            } else {
                Ok(())
            }
        }
    }

    impl ServiceControl for FakeServices {
        fn request_stop(&mut self, name: &str) -> Result<(), OsError> {
            self.call("stop", name)?;
            self.running.retain(|running| *running != name);
            Ok(())
        }
        fn wait_stopped(&mut self, name: &str) -> Result<(), OsError> {
            self.call("wait", name)
        }
        fn settle(&mut self, name: &str) {
            let _ = self.call("settle", name);
        }
        fn start(&mut self, name: &str) -> Result<(), OsError> {
            self.call("start", name)?;
            let name = ["Audiosrv", "A", "B"]
                .into_iter()
                .find(|known| *known == name)
                .expect("a known service");
            if !self.running.contains(&name) {
                self.running.push(name);
            }
            Ok(())
        }
    }

    /// A service whose state changes with time: the state from each second on. Every pause is a
    /// second; a start of a stopped service makes it run, one of any other is refused with 1056.
    struct TimedService {
        states: Vec<(u64, SERVICE_STATUS_CURRENT_STATE)>,
        now: u64,
    }

    impl TimedService {
        fn new(states: &[(u64, SERVICE_STATUS_CURRENT_STATE)]) -> Self {
            Self {
                states: states.to_vec(),
                now: 0,
            }
        }

        fn current(&self) -> SERVICE_STATUS_CURRENT_STATE {
            self.states
                .iter()
                .rfind(|(from, _)| *from <= self.now)
                .expect("a state from 0 on")
                .1
        }
    }

    impl ServiceProbe for TimedService {
        fn state(&mut self) -> Result<SERVICE_STATUS_CURRENT_STATE, OsError> {
            Ok(self.current())
        }
        fn start(&mut self) -> Result<(), u32> {
            if self.current() != SERVICE_STOPPED {
                return Err(1056);
            }
            self.states = vec![(0, SERVICE_RUNNING)];
            Ok(())
        }
        fn pause(&mut self) -> Duration {
            self.now += 1;
            Duration::from_secs(self.now)
        }
    }

    #[test]
    fn a_service_that_stops_late_is_waited_for_and_started_again() {
        let secs = Duration::from_secs;
        // Every answer after which the service may still stop counts as a stop; a refusal does not.
        for code in [1053, 1061, 1062] {
            assert!(may_stop_after(code), "{code}");
        }
        for code in [5, 1051, 1052] {
            assert!(!may_stop_after(code), "{code}");
        }
        // Stopping for longer than the normal limit: waited for while it says so.
        let mut service = TimedService::new(&[(0, SERVICE_STOP_PENDING), (30, SERVICE_STOPPED)]);
        settle_service(&mut service, secs(20), secs(40));
        assert_eq!(service.now, 30);
        // Still running after a stop it did not answer: waited for up to the normal limit.
        let mut service = TimedService::new(&[(0, SERVICE_RUNNING), (12, SERVICE_STOPPED)]);
        settle_service(&mut service, secs(20), secs(40));
        assert_eq!(service.now, 12);
        for (state, limit) in [(SERVICE_RUNNING, 20), (SERVICE_STOP_PENDING, 40)] {
            let mut service = TimedService::new(&[(0, state)]);
            settle_service(&mut service, secs(20), secs(40));
            assert_eq!(service.now, limit);
        }
        // The start comes while it is still stopping ("already running"): it is started again.
        let mut service = TimedService::new(&[(0, SERVICE_STOP_PENDING), (5, SERVICE_STOPPED)]);
        assert!(start_until_running(&mut service, secs(15)).is_ok());
        assert_eq!(service.current(), SERVICE_RUNNING);
        let mut service = TimedService::new(&[(0, SERVICE_STOP_PENDING)]);
        assert!(start_until_running(&mut service, secs(15)).is_err());
        assert_eq!(service.now, 15);
        let mut service = TimedService::new(&[(0, SERVICE_RUNNING)]);
        assert!(start_until_running(&mut service, secs(15)).is_ok());
        assert_eq!(service.now, 0);
    }

    fn restart(fail: &[&'static str]) -> (FakeServices, Result<(), OsError>) {
        let mut services = FakeServices {
            running: vec!["Audiosrv", "A", "B"],
            fail: fail.to_vec(),
            ..FakeServices::default()
        };
        let result = restart_services(&mut services, "Audiosrv", &["A".to_owned(), "B".to_owned()]);
        services.running.sort_unstable();
        (services, result)
    }

    #[test]
    fn an_interrupted_audiosrv_restart_starts_every_stopped_service_again() {
        let all = ["A", "Audiosrv", "B"];
        let (services, result) = restart(&[]);
        assert!(result.is_ok());
        assert_eq!(services.running, all);
        assert_eq!(
            services.calls,
            [
                "stop A",
                "wait A",
                "stop B",
                "wait B",
                "stop Audiosrv",
                "wait Audiosrv",
                "start Audiosrv",
                "start B",
                "start A"
            ]
        );
        // STOP accepted but too slow, or refused, at every service: everything runs again, the
        // still stopping one was waited for, and the first error is reported.
        for fail in [
            "wait A",
            "stop B",
            "wait B",
            "stop Audiosrv",
            "wait Audiosrv",
        ] {
            let (services, result) = restart(&[fail]);
            assert_eq!(result.unwrap_err().code, 1460, "{fail}");
            assert_eq!(services.running, all, "{fail}: {:?}", services.calls);
            let settled = services
                .calls
                .iter()
                .position(|call| call.starts_with("settle"));
            let started = services
                .calls
                .iter()
                .position(|call| call == "start Audiosrv");
            assert!(settled.is_some() && settled < started, "{fail}");
        }
        // Nothing was stopped: nothing is started either.
        let (services, result) = restart(&["stop A"]);
        assert!(result.is_err());
        assert_eq!(services.calls, ["stop A"]);
        // One dependent that does not start does not keep the others down.
        let (services, result) = restart(&["start B"]);
        assert!(result.is_err());
        assert_eq!(services.running, ["A", "Audiosrv"]);
    }

    #[test]
    fn an_endpoint_that_is_not_there_never_counts_as_playing() {
        use std::cell::Cell;
        use windows::Win32::Media::Audio::{
            DEVICE_STATE_ACTIVE, DEVICE_STATE_DISABLED, DEVICE_STATE_NOTPRESENT,
            DEVICE_STATE_UNPLUGGED,
        };
        let failed = || Err(crate::os::OsError::new("GetSessionEnumerator", 4));
        for gone in [
            DEVICE_STATE_DISABLED,
            DEVICE_STATE_NOTPRESENT,
            DEVICE_STATE_UNPLUGGED,
        ] {
            assert!(!endpoint_may_be_in_use(&|| Ok(gone), &failed), "{gone:?}");
        }
        // On an active endpoint its sessions decide, and an unknown answer counts as active.
        let active = || Ok(DEVICE_STATE_ACTIVE);
        assert!(endpoint_may_be_in_use(&active, &|| Ok(true)));
        assert!(!endpoint_may_be_in_use(&active, &|| Ok(false)));
        assert!(endpoint_may_be_in_use(&active, &failed));
        assert!(endpoint_may_be_in_use(
            &|| Err(crate::os::OsError::new("GetState", 5)),
            &failed
        ));
        // Unplugged between the two questions.
        let asked = Cell::new(0);
        let leaving = || {
            asked.set(asked.get() + 1);
            Ok(if asked.get() == 1 {
                DEVICE_STATE_ACTIVE
            } else {
                DEVICE_STATE_NOTPRESENT
            })
        };
        assert!(!endpoint_may_be_in_use(&leaving, &failed));
    }

    #[test]
    fn only_the_active_console_session_may_observe_audio_sessions() {
        assert!(sessions_can_observe(Some(1), Some(1)));
        assert!(sessions_can_observe(Some(7), Some(7)));
        // LocalSystem in session 0 looking at the console user's session 1: fail closed.
        assert!(!sessions_can_observe(Some(0), Some(1)));
        // Different user session, no console user, failed query, session 0: fail closed.
        assert!(!sessions_can_observe(Some(2), Some(1)));
        assert!(!sessions_can_observe(Some(0), Some(0)));
        assert!(!sessions_can_observe(Some(1), Some(u32::MAX)));
        assert!(!sessions_can_observe(Some(1), None));
        assert!(!sessions_can_observe(None, Some(1)));
        assert!(!sessions_can_observe(None, None));
    }

    #[test]
    fn device_format_channels_skip_the_serialized_propvariant_header() {
        let mut blob = vec![0x41, 0, 0, 0, 1, 0, 0, 0];
        blob.extend_from_slice(&[
            0xFE, 0xFF, 2, 0, 0x80, 0xBB, 0, 0, 0, 0xEE, 2, 0, 4, 0, 16, 0, 0, 0,
        ]);
        assert_eq!(super::capture_format_channels(&blob), Some(2));
        assert_eq!(super::capture_format_channels(&blob[8..]), Some(2));
        blob[10] = 4;
        assert_eq!(super::capture_format_channels(&blob), Some(4));
        blob.truncate(20);
        assert_eq!(super::capture_format_channels(&blob), None);
        assert_eq!(super::capture_format_channels(&[1, 0, 1]), None);
    }
}
