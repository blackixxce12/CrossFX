//! Read-only registry facts of the APO for the status and `--self-test`, and the app's paper
//! `HKCU\Software\CrossFX\Mode` record (rev 4 R4-D42, TECH-7).
//!
//! Everything here is read-only except [`write_mode_record`]; no value is written outside
//! `HKCU\Software\CrossFX\Mode`, and the helper's admin-only journal value is never opened.

use std::path::Path;

use crossfx_core::apo::{
    APO_CONTEXT_GUID, APO_DLL_NAME, CLSID_CAPTURE_APO, CLSID_RENDER_APO,
    PKEY_COMPOSITE_FX_ENDPOINT, PKEY_COMPOSITE_MFX,
};
use windows::Win32::Foundation::{
    ERROR_CANCELLED, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_CREATE_SUB_KEY, KEY_ENUMERATE_SUB_KEYS,
    KEY_QUERY_VALUE, KEY_SET_VALUE, KEY_WOW64_64KEY, KEY_WRITE, REG_CREATE_KEY_DISPOSITION,
    REG_DWORD, REG_OPTION_NON_VOLATILE, REG_QWORD, REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE,
    RegCloseKey, RegCreateKeyExW, RegEnumKeyExW, RegFlushKey, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW,
};
use windows::core::PCWSTR;

use super::wide;

use crate::app::apo::ApoRecordInfo;
use crate::app::mode_record::ModeRecordSnapshot;

/// `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render`.
const RENDER_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render";
/// `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture`.
const CAPTURE_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture";
/// `PKEY_Device_FriendlyName` / `PKEY_Device_DeviceDesc` of a capture endpoint's `Properties`.
const PKEY_DEVICE_FRIENDLY_NAME: &str = "{a45c254e-df1c-4efd-8020-67d146a850e0},14";
const PKEY_DEVICE_DESC: &str = "{a45c254e-df1c-4efd-8020-67d146a850e0},2";
/// `HKLM\SOFTWARE\Classes`.
const CLASSES_KEY: &str = r"SOFTWARE\Classes";

/// A read-only snapshot of the APO's registration in the registry, for `--self-test`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApoRegistration {
    /// `Classes\CLSID\{CLSID}` exists.
    pub com_class: bool,
    /// `Classes\AudioEngine\AudioProcessingObjects\{CLSID}` exists.
    pub audio_engine: bool,
    /// The compiled `<Program Files>\CrossFX\crossfx_apo.dll` exists and is a native x64 PE
    /// file, and `InprocServer32` names exactly that path (read-only, independent of the
    /// helper).
    pub dll_present: bool,
    /// Render endpoints whose composite EFX list names CrossFX's CLSID.
    pub listed_endpoints: usize,
    /// Listed endpoints that also have the CAPX context key.
    pub listed_with_context: usize,
    /// `EngineState\Registered = 1`.
    pub state_registered: bool,
    /// `EngineState\RemovedByUser = 1`.
    pub removed_by_user: bool,
    /// `EngineState\PendingRemoval = 1`.
    pub pending_removal: bool,
    /// The capture CLSID's COM class (`Classes\CLSID\{CLSID_CAPTURE}`) exists.
    pub capture_com_class: bool,
    /// The capture CLSID's `AudioEngine\AudioProcessingObjects` key exists.
    pub capture_audio_engine: bool,
    /// The capture `InprocServer32` names the compiled x64 DLL (and the DLL check passes).
    pub capture_dll_present: bool,
    /// Capture endpoints whose composite MFX `,14` list names the capture CLSID.
    pub capture_listed_endpoints: usize,
    /// Capture endpoints that also have the CAPX context key.
    pub capture_listed_with_context: usize,
    /// Friendly names of the capture endpoints listing the capture CLSID (or their GUIDs).
    pub capture_names: Vec<String>,
}

impl ApoRegistration {
    /// Whether the render effect's registration is complete and listed on at least one endpoint.
    #[must_use]
    pub fn registered(&self) -> bool {
        self.com_class
            && self.audio_engine
            && self.dll_present
            && self.listed_endpoints > 0
            && self.listed_with_context > 0
    }

    /// Whether the capture effect's registration is complete and listed on at least one
    /// microphone.
    #[must_use]
    pub fn capture_registered(&self) -> bool {
        self.capture_com_class
            && self.capture_audio_engine
            && self.capture_dll_present
            && self.capture_listed_endpoints > 0
            && self.capture_listed_with_context > 0
    }

    /// A capture endpoint lists the capture CLSID but its COM class, AudioEngine entry, DLL or
    /// context key is missing (or only some listed microphones have the context key).
    #[must_use]
    pub fn capture_listed_broken(&self) -> bool {
        self.capture_listed_endpoints > 0
            && (!self.capture_com_class
                || !self.capture_audio_engine
                || !self.capture_dll_present
                || self.capture_listed_with_context != self.capture_listed_endpoints)
    }

    /// A capture COM class, AudioEngine entry or DLL registration exists while no capture endpoint
    /// lists the capture CLSID.
    #[must_use]
    pub fn capture_com_without_endpoint(&self) -> bool {
        (self.capture_com_class || self.capture_audio_engine || self.capture_dll_present)
            && self.capture_listed_endpoints == 0
    }

    /// Whether nothing of a registration is there at all (fresh, or removed cleanly).
    #[must_use]
    pub fn not_set_up(&self) -> bool {
        !self.com_class
            && !self.audio_engine
            && !self.dll_present
            && self.listed_endpoints == 0
            && !self.state_registered
            && !self.capture_com_class
            && !self.capture_audio_engine
            && !self.capture_dll_present
            && self.capture_listed_endpoints == 0
    }
}

fn reg_open(root: HKEY, subkey: &str, access: REG_SAM_FLAGS) -> Result<Option<HKEY>, u32> {
    let key = wide(subkey);
    let mut handle = HKEY::default();
    // SAFETY: NUL-terminated wide key that outlives the call; `handle` is a local.
    let status = unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR(key.as_ptr()),
            Some(0),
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

fn query_value(handle: HKEY, name: &str) -> Result<Option<(u32, Vec<u8>)>, u32> {
    let value = wide(name);
    let mut kind = REG_VALUE_TYPE::default();
    let mut size = 0_u32;
    // SAFETY: `handle` is open; the value name is NUL-terminated; out-pointers are locals.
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
    if size > 0 {
        let mut read = size;
        // SAFETY: the buffer is `read` bytes and `handle` is open.
        let status = unsafe {
            RegQueryValueExW(
                handle,
                PCWSTR(value.as_ptr()),
                None,
                Some(&raw mut kind),
                Some(bytes.as_mut_ptr()),
                Some(&raw mut read),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(status.0);
        }
        bytes.truncate(read as usize);
    } else {
        // Zero-length value: the second query above already answered with no bytes.
    }
    Ok(Some((kind.0, bytes)))
}

fn reg_get_raw(root: HKEY, subkey: &str, name: &str) -> Option<(u32, Vec<u8>)> {
    let handle = reg_open(root, subkey, KEY_QUERY_VALUE).ok().flatten()?;
    let result = query_value(handle, name).ok().flatten();
    // SAFETY: the key opened above, closed once.
    let _ = unsafe { RegCloseKey(handle) };
    result
}

fn reg_key_exists(root: HKEY, subkey: &str) -> bool {
    reg_open(root, subkey, KEY_QUERY_VALUE)
        .ok()
        .flatten()
        .is_some_and(|handle| {
            // SAFETY: the key opened above, closed once.
            let _ = unsafe { RegCloseKey(handle) };
            true
        })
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
        // SAFETY: `handle` is open; `buffer` and `length` are local and live through the call.
        let status = unsafe {
            RegEnumKeyExW(
                handle,
                index,
                Some(windows::core::PWSTR(buffer.as_mut_ptr())),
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
            // SAFETY: the key opened above, closed once.
            let _ = unsafe { RegCloseKey(handle) };
            return Err(status.0);
        }
        out.push(String::from_utf16_lossy(&buffer[..length as usize]));
        index += 1;
    }
    // SAFETY: the key opened above, closed once.
    let _ = unsafe { RegCloseKey(handle) };
    Ok(out)
}

fn decode_sz(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 2 || !bytes.len().is_multiple_of(2) {
        // An empty REG_SZ is two NUL bytes; anything shorter is malformed.
        return bytes.is_empty().then(String::new);
    }
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    Some(String::from_utf16_lossy(&units[..end]))
}

fn decode_dword(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn value_names_clsid(kind: u32, bytes: &[u8]) -> bool {
    value_names_clsid_for(kind, bytes, CLSID_RENDER_APO)
}

fn value_names_clsid_for(kind: u32, bytes: &[u8], clsid: &str) -> bool {
    let matches = |name: &str| name.trim().eq_ignore_ascii_case(clsid);
    if kind == REG_SZ.0 {
        return decode_sz(bytes).is_some_and(|name| matches(&name));
    }
    // REG_MULTI_SZ: a run of NUL-terminated strings ending in an empty one.
    if kind == windows::Win32::System::Registry::REG_MULTI_SZ.0 && bytes.len().is_multiple_of(2) {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        let mut start = 0_usize;
        while start < units.len() {
            let end = units[start..]
                .iter()
                .position(|&u| u == 0)
                .map_or(units.len(), |offset| start + offset);
            if end > start && matches(&String::from_utf16_lossy(&units[start..end])) {
                return true;
            }
            start = end + 1;
        }
    }
    false
}

/// The compiled APO DLL location: `<Program Files>\CrossFX\crossfx_apo.dll`, from the known-folder
/// API (never an environment variable).
#[must_use]
pub fn installed_apo_dll_path() -> Option<std::path::PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    use windows::core::PWSTR;
    // SAFETY: a known folder id and no token; the returned string is ours to free once copied.
    let path: PWSTR =
        unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None) }.ok()?;
    // SAFETY: a NUL-terminated wide string the call allocated; freed once on every path.
    let text = unsafe { path.to_string() };
    // SAFETY: allocated by the shell with the COM allocator, freed once.
    unsafe { CoTaskMemFree(Some(path.0.cast_const().cast())) };
    let text = text.ok()?;
    Some(
        std::path::PathBuf::from(text)
            .join(crossfx_core::identity::PRODUCT)
            .join(APO_DLL_NAME),
    )
}

/// Pure seam of the self-test's DLL check: `InprocServer32` must name the compiled DLL
/// case-insensitively and `dll_ok` must accept it (exists, native x64 PE); anything missing fails
/// closed.
fn registered_dll_ok(
    recorded: Option<&str>,
    compiled: Option<&Path>,
    dll_ok: impl FnOnce(&Path) -> bool,
) -> bool {
    let Some(compiled) = compiled else {
        return false;
    };
    recorded.is_some_and(|recorded| crossfx_core::apo::inproc_matches_compiled(recorded, compiled))
        && dll_ok(compiled)
}

fn flag(name: &str) -> bool {
    matches!(
        reg_get_raw(HKEY_LOCAL_MACHINE, crossfx_core::apo::APO_STATE_KEY, name),
        Some((kind, bytes)) if kind == REG_DWORD.0 && decode_dword(&bytes) == Some(1)
    )
}

/// `--status --json`'s `apo.registered_by` and `apo.pending_removal`, read from `EngineState`.
#[must_use]
pub fn read_record() -> ApoRecordInfo {
    let registered_by = match reg_get_raw(
        HKEY_LOCAL_MACHINE,
        crossfx_core::apo::APO_STATE_KEY,
        "RegisteredBy",
    ) {
        Some((kind, bytes)) if kind == REG_SZ.0 => decode_sz(&bytes)
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty()),
        _ => None,
    };
    ApoRecordInfo {
        registered_by,
        pending_removal: flag("PendingRemoval"),
    }
}

/// The read-only registration snapshot for `--self-test` and the status.
///
/// # Errors
///
/// A registry enumeration failed.
pub fn read_registration() -> Result<ApoRegistration, u32> {
    let clsid_key = format!(r"{CLASSES_KEY}\CLSID\{CLSID_RENDER_APO}");
    let inproc_key = format!(r"{clsid_key}\InprocServer32");
    let com_class = reg_key_exists(HKEY_LOCAL_MACHINE, &clsid_key);
    let recorded = match reg_get_raw(HKEY_LOCAL_MACHINE, &inproc_key, "") {
        Some((kind, bytes)) if kind == REG_SZ.0 => decode_sz(&bytes),
        _ => None,
    };
    let compiled = installed_apo_dll_path();
    let dll_present = registered_dll_ok(
        recorded.as_deref(),
        compiled.as_deref(),
        crossfx_core::apo::dll_is_native_x64,
    );
    let audio_engine = reg_key_exists(
        HKEY_LOCAL_MACHINE,
        &format!(r"{CLASSES_KEY}\AudioEngine\AudioProcessingObjects\{CLSID_RENDER_APO}"),
    );
    let mut listed_endpoints = 0_usize;
    let mut listed_with_context = 0_usize;
    for guid in reg_enum_subkeys(HKEY_LOCAL_MACHINE, RENDER_KEY)? {
        let fx_key = format!(r"{RENDER_KEY}\{guid}\FxProperties");
        let lists = reg_get_raw(HKEY_LOCAL_MACHINE, &fx_key, PKEY_COMPOSITE_FX_ENDPOINT)
            .is_some_and(|(kind, bytes)| value_names_clsid(kind, &bytes));
        if lists {
            listed_endpoints += 1;
            if reg_key_exists(HKEY_LOCAL_MACHINE, &format!(r"{fx_key}\{APO_CONTEXT_GUID}")) {
                listed_with_context += 1;
            }
        }
    }
    let capture_clsid_key = format!(r"{CLASSES_KEY}\CLSID\{CLSID_CAPTURE_APO}");
    let capture_inproc_key = format!(r"{capture_clsid_key}\InprocServer32");
    let capture_com_class = reg_key_exists(HKEY_LOCAL_MACHINE, &capture_clsid_key);
    let capture_recorded = match reg_get_raw(HKEY_LOCAL_MACHINE, &capture_inproc_key, "") {
        Some((kind, bytes)) if kind == REG_SZ.0 => decode_sz(&bytes),
        _ => None,
    };
    let capture_dll_present = registered_dll_ok(
        capture_recorded.as_deref(),
        compiled.as_deref(),
        crossfx_core::apo::dll_is_native_x64,
    );
    let capture_audio_engine = reg_key_exists(
        HKEY_LOCAL_MACHINE,
        &format!(r"{CLASSES_KEY}\AudioEngine\AudioProcessingObjects\{CLSID_CAPTURE_APO}"),
    );
    let mut capture_listed_endpoints = 0_usize;
    let mut capture_listed_with_context = 0_usize;
    let mut capture_names = Vec::new();
    for guid in reg_enum_subkeys(HKEY_LOCAL_MACHINE, CAPTURE_KEY)? {
        let fx_key = format!(r"{CAPTURE_KEY}\{guid}\FxProperties");
        let lists = reg_get_raw(HKEY_LOCAL_MACHINE, &fx_key, PKEY_COMPOSITE_MFX)
            .is_some_and(|(kind, bytes)| value_names_clsid_for(kind, &bytes, CLSID_CAPTURE_APO));
        if lists {
            capture_listed_endpoints += 1;
            if reg_key_exists(HKEY_LOCAL_MACHINE, &format!(r"{fx_key}\{APO_CONTEXT_GUID}")) {
                capture_listed_with_context += 1;
            }
            let props_key = format!(r"{CAPTURE_KEY}\{guid}\Properties");
            let name = reg_get_raw(HKEY_LOCAL_MACHINE, &props_key, PKEY_DEVICE_FRIENDLY_NAME)
                .or_else(|| reg_get_raw(HKEY_LOCAL_MACHINE, &props_key, PKEY_DEVICE_DESC))
                .and_then(|(kind, bytes)| (kind == REG_SZ.0).then(|| decode_sz(&bytes)).flatten())
                .map(|name| name.trim().to_owned())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| guid.clone());
            capture_names.push(name);
        }
    }
    Ok(ApoRegistration {
        com_class,
        audio_engine,
        dll_present,
        listed_endpoints,
        listed_with_context,
        state_registered: flag("Registered"),
        removed_by_user: flag("RemovedByUser"),
        pending_removal: flag("PendingRemoval"),
        capture_com_class,
        capture_audio_engine,
        capture_dll_present,
        capture_listed_endpoints,
        capture_listed_with_context,
        capture_names,
    })
}

fn encode_sz(text: &str) -> Vec<u8> {
    let mut units: Vec<u16> = text.encode_utf16().collect();
    units.push(0);
    units.into_iter().flat_map(u16::to_le_bytes).collect()
}

fn create_key(root: HKEY, subkey: &str) -> Result<HKEY, u32> {
    let key = wide(subkey);
    let mut handle = HKEY::default();
    let mut disposition = REG_CREATE_KEY_DISPOSITION::default();
    // SAFETY: NUL-terminated key and out-pointers that are locals.
    let status = unsafe {
        RegCreateKeyExW(
            root,
            PCWSTR(key.as_ptr()),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE | KEY_CREATE_SUB_KEY | KEY_WRITE | KEY_WOW64_64KEY,
            None,
            &raw mut handle,
            Some(&raw mut disposition),
        )
    };
    if status == ERROR_SUCCESS {
        Ok(handle)
    } else {
        Err(status.0)
    }
}

fn set_value(handle: HKEY, name: &str, kind: REG_VALUE_TYPE, bytes: &[u8]) -> Result<(), u32> {
    let value = wide(name);
    // SAFETY: `handle` is open; the name is NUL-terminated; `bytes` is valid for its length.
    let status =
        unsafe { RegSetValueExW(handle, PCWSTR(value.as_ptr()), Some(0), kind, Some(bytes)) };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(status.0)
    }
}

const MODE_KEY: &str = r"Software\CrossFX\Mode";

fn decode_mode_record(
    audio_mode: Option<(u32, Vec<u8>)>,
    effective: Option<(u32, Vec<u8>)>,
    effective_at: Option<(u32, Vec<u8>)>,
    mic_apo_due: Option<(u32, Vec<u8>)>,
) -> Option<ModeRecordSnapshot> {
    let audio_mode = match audio_mode {
        Some((kind, bytes)) if kind == REG_SZ.0 => decode_sz(&bytes)?,
        _ => return None,
    };
    let effective = match effective {
        Some((kind, bytes)) if kind == REG_SZ.0 => decode_sz(&bytes)?,
        _ => return None,
    };
    let effective_at = match effective_at {
        Some((kind, bytes)) if kind == REG_QWORD.0 && bytes.len() == 8 => {
            u64::from_le_bytes(bytes.try_into().ok()?)
        }
        _ => return None,
    };
    // `mic_apo_due` is absent in 1.1 records: read as the empty string (not due). When present
    // it must be a REG_SZ.
    let mic_apo_due = match mic_apo_due {
        None => String::new(),
        Some((kind, bytes)) if kind == REG_SZ.0 => decode_sz(&bytes)?,
        _ => return None,
    };
    Some(ModeRecordSnapshot {
        audio_mode,
        effective,
        effective_at,
        mic_apo_due,
    })
}

/// The existing paper record `HKCU\Software\CrossFX\Mode`, for the app's writer to hydrate at
/// startup (so `effective_at` changes only when `effective` changes). Read-only; `None` when
/// absent or malformed.
#[must_use]
pub fn read_mode_record() -> Option<ModeRecordSnapshot> {
    decode_mode_record(
        reg_get_raw(HKEY_CURRENT_USER, MODE_KEY, "audio_mode"),
        reg_get_raw(HKEY_CURRENT_USER, MODE_KEY, "effective"),
        reg_get_raw(HKEY_CURRENT_USER, MODE_KEY, "effective_at"),
        reg_get_raw(HKEY_CURRENT_USER, MODE_KEY, "mic_apo_due"),
    )
}

/// Write the paper record `HKCU\Software\CrossFX\Mode`: `audio_mode`, `effective` and
/// `mic_apo_due` (REG_SZ), `effective_at` (REG_QWORD, a UTC FILETIME), and flush the key.
/// `mic_apo_due` is written even when empty and never deleted (plan 2.2).
///
/// # Errors
///
/// The Win32 error code of the first failing registry call.
pub fn write_mode_record(record: &ModeRecordSnapshot) -> Result<(), u32> {
    let handle = create_key(HKEY_CURRENT_USER, MODE_KEY)?;
    let result = (|| {
        set_value(handle, "audio_mode", REG_SZ, &encode_sz(&record.audio_mode))?;
        set_value(handle, "effective", REG_SZ, &encode_sz(&record.effective))?;
        set_value(
            handle,
            "effective_at",
            REG_QWORD,
            &record.effective_at.to_le_bytes(),
        )?;
        set_value(
            handle,
            "mic_apo_due",
            REG_SZ,
            &encode_sz(&record.mic_apo_due),
        )?;
        // SAFETY: `handle` is open.
        let flushed = unsafe { RegFlushKey(handle) };
        if flushed == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(flushed.0)
        }
    })();
    // SAFETY: the key created above, closed once.
    let _ = unsafe { RegCloseKey(handle) };
    result
}

/// Write one REG_SZ of `HKCU\Software\CrossFX\Mode`, and flush the key.
fn write_mode_text(name: &str, text: &str) -> Result<(), u32> {
    let handle = create_key(HKEY_CURRENT_USER, MODE_KEY)?;
    let result = set_value(handle, name, REG_SZ, &encode_sz(text)).and_then(|()| {
        // SAFETY: `handle` is open.
        let flushed = unsafe { RegFlushKey(handle) };
        if flushed == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(flushed.0)
        }
    });
    // SAFETY: the key created above, closed once.
    let _ = unsafe { RegCloseKey(handle) };
    result
}

/// Write `mic_apo_keep`: the microphones the capture APO stays on although another one is due
/// ([`crossfx_core::apo_vendor::keep_text`]). Before the `mic_apo_due` it goes with.
///
/// # Errors
///
/// The Win32 error code of the failing registry call.
pub fn write_mic_apo_keep(text: &str) -> Result<(), u32> {
    write_mode_text("mic_apo_keep", text)
}

/// The microphones `mic_apo_keep` names; none where it is absent (up to 1.2.x) or no text.
#[must_use]
pub fn read_mic_apo_keep() -> Vec<String> {
    match reg_get_raw(HKEY_CURRENT_USER, MODE_KEY, "mic_apo_keep") {
        Some((kind, bytes)) if kind == REG_SZ.0 => decode_sz(&bytes)
            .map(|text| crossfx_core::apo_vendor::parse_keep(&text))
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Write `apo_output_due`: the playback device the helper's next `--output-…` run is about.
/// Returns success.
#[must_use]
pub fn write_output_due(endpoint: &str) -> bool {
    match write_mode_text("apo_output_due", endpoint) {
        Ok(()) => true,
        Err(code) => {
            log::warn!("could not write apo_output_due (Win32 error {code})");
            false
        }
    }
}

/// How long the helper may take to say its plan: it reads the registry and the endpoints only.
const PLAN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// Ask the installed helper for its plan: `plan --json`, with the rights CrossFX has, no window
/// and no administrator prompt. It writes nothing. Called on a thread of its own.
///
/// # Errors
///
/// Why there is no plan.
pub fn read_plan()
-> Result<crossfx_core::apo_offers::EffectPlan, crossfx_core::apo_offers::PlanFailure> {
    use crossfx_core::apo_offers::PlanFailure;

    let Some(helper) = installed_helper_path().filter(|path| path.is_file()) else {
        return Err(PlanFailure::Missing);
    };
    match output_of(&helper, &["plan", "--json"], PLAN_TIMEOUT) {
        Ok(json) => crate::app::effect_setup::parse_plan(&json),
        Err(error) => {
            log::warn!("the APO helper gave no plan: {error}");
            Err(PlanFailure::Unreadable)
        }
    }
}

/// What `program` prints when run hidden with `arguments`, ended after `timeout`.
fn output_of(
    program: &Path,
    arguments: &[&str],
    timeout: std::time::Duration,
) -> Result<String, String> {
    use std::io::Read as _;
    use std::os::windows::process::CommandExt as _;
    use std::process::{Command, Stdio};
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;

    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(|error| format!("it could not be started: {error}"))?;
    // Read while it runs: a plan longer than the pipe would otherwise hold it up for good.
    let stdout = child.stdout.take();
    let (tx, rx) = crossbeam_channel::bounded(1);
    let reader = std::thread::Builder::new()
        .name("crossfx-apo-plan-out".to_owned())
        .spawn(move || {
            let mut bytes = Vec::new();
            let read = stdout.is_some_and(|mut out| out.read_to_end(&mut bytes).is_ok());
            let _ = tx.send(read.then_some(bytes));
        });
    let end = |child: &mut std::process::Child| {
        let _ = child.kill();
        let _ = child.wait();
    };
    if let Err(error) = reader {
        end(&mut child);
        return Err(format!("its output could not be read: {error}"));
    }
    let Ok(bytes) = rx.recv_timeout(timeout) else {
        end(&mut child);
        return Err("it did not end in time".to_owned());
    };
    // Its output has ended, so it has, or is about to.
    let status = child
        .wait()
        .map_err(|error| format!("waiting for it failed: {error}"))?;
    if !status.success() {
        return Err(format!("it ended with {status}"));
    }
    let bytes = bytes.ok_or("its output could not be read")?;
    String::from_utf8(bytes).map_err(|_| "its output is no text".to_owned())
}

/// Minimum interval between two capture-removal task wakes from this process: a rapid series of
/// `mic_apo_due` changes (dragging the microphone list, a cable toggling) wakes the task at most
/// once per window; the task's own minute repetition is the fallback, so nothing is lost.
const CAPTURE_WAKE_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(2);

/// Whether a wake is due given the previous wake time: the first one always, later ones only
/// once the cooldown elapsed. Pure so the rate-limit rule is testable.
fn capture_wake_due(last: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    last.is_none_or(|at| now.saturating_duration_since(at) >= CAPTURE_WAKE_COOLDOWN)
}

/// Wake the hidden SYSTEM task `CrossFX Engine Repair` (`task-c`) best-effort so the console user's
/// `mic_apo_due` change is acted on before the minute repetition. Uses Task Scheduler COM
/// (`IRegisteredTask::Run` on the task the console user's SID was granted Run on), so the wake
/// needs neither an elevated token nor a child process; every failure is logged and ignored (the
/// task's minute repetition is the fallback). One-shot: the task's `IgnoreNew` and its 2-minute
/// execution limit keep one run from overlapping another; this call itself is rate-limited by
/// `CAPTURE_WAKE_COOLDOWN`.
pub fn wake_capture_removal() {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::System::TaskScheduler::{ITaskService, TaskScheduler};
    use windows::Win32::System::Variant::VARIANT;
    use windows::core::BSTR;

    static LAST_WAKE: std::sync::OnceLock<std::sync::Mutex<Option<std::time::Instant>>> =
        std::sync::OnceLock::new();
    let now = std::time::Instant::now();
    let slot = LAST_WAKE.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(mut last) = slot.lock() {
        if !capture_wake_due(*last, now) {
            log::debug!("capture task wake: within the cooldown, skipped");
            return;
        }
        *last = Some(now);
    }

    let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let result = (|| -> windows::core::Result<()> {
        let service: ITaskService =
            unsafe { CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER) }?;
        let empty = VARIANT::default();
        unsafe { service.Connect(&empty, &empty, &empty, &empty) }?;
        let folder = unsafe { service.GetFolder(&BSTR::from("\\")) }?;
        let task =
            unsafe { folder.GetTask(&BSTR::from(crossfx_core::apo::ENGINE_REPAIR_TASK_NAME)) }?;
        let _running = unsafe { task.Run(&empty) }?;
        Ok(())
    })();
    if let Err(error) = result {
        log::warn!(
            "capture task wake: the Task Scheduler could not run {} ({error}); the periodic run stays the fallback",
            crossfx_core::apo::ENGINE_REPAIR_TASK_NAME
        );
    }
    if init.is_ok() {
        unsafe { CoUninitialize() };
    }
}

/// The helper's compiled-in location: `<Program Files>\CrossFX\crossfx-apo-setup.exe`, from the
/// known-folder API (never an environment variable an unelevated caller could set).
#[must_use]
pub fn installed_helper_path() -> Option<std::path::PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    use windows::core::PWSTR;
    // SAFETY: a known folder id and no token; the returned string is ours to free once copied.
    let path: PWSTR =
        unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None) }.ok()?;
    // SAFETY: a NUL-terminated wide string the call allocated; freed once on every path.
    let text = unsafe { path.to_string() };
    // SAFETY: allocated by the shell with the COM allocator, freed once.
    unsafe { CoTaskMemFree(Some(path.0.cast_const().cast())) };
    let text = text.ok()?;
    Some(
        std::path::PathBuf::from(text)
            .join(crossfx_core::identity::PRODUCT)
            .join(crossfx_core::apo::APO_SETUP_EXE),
    )
}

/// Run the elevated helper as the user's administrator token and wait for it, bounded by
/// `crate::app::apo::APO_HELPER_TIMEOUT`. No test calls this: the app's test constructors
/// replace it with a seam.
pub fn run_helper(request: crate::app::apo::ApoHelperRequest) -> crate::app::apo::ApoHelperResult {
    use crate::app::apo::{APO_HELPER_TIMEOUT, ApoHelperResult, result_from_exit_code};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::{HSTRING, PCWSTR, w};

    let Some(helper) = installed_helper_path() else {
        log::warn!("APO helper: Program Files cannot be resolved");
        return ApoHelperResult::Missing;
    };
    if !helper.is_file() {
        log::warn!("APO helper not found at {}", helper.display());
        return ApoHelperResult::Missing;
    }
    let file = HSTRING::from(helper.as_os_str());
    let parameters = HSTRING::from(request.parameters());
    let verb = w!("runas");
    let mut info = SHELLEXECUTEINFOW {
        cbSize: u32::try_from(std::mem::size_of::<SHELLEXECUTEINFOW>()).unwrap_or(0),
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: SW_HIDE.0,
        ..SHELLEXECUTEINFOW::default()
    };
    // SAFETY: `info` is a valid SHELLEXECUTEINFOW whose strings live through the call; the shell
    // fills its process handle, closed below.
    if let Err(error) = unsafe { ShellExecuteExW(&raw mut info) } {
        let code = error.code().0.cast_unsigned() & 0xFFFF;
        if code == ERROR_CANCELLED.0 || error.code() == ERROR_CANCELLED.to_hresult() {
            log::info!("APO helper: the administrator prompt was cancelled");
            return ApoHelperResult::Cancelled;
        }
        log::warn!("APO helper could not be started: {error}");
        return ApoHelperResult::Missing;
    }
    let process = info.hProcess;
    if process.is_invalid() {
        log::warn!("APO helper started without a process handle");
        return ApoHelperResult::Failed(1);
    }
    // SAFETY: `process` is the handle the shell returned, alive until closed below.
    let waited = unsafe {
        WaitForSingleObject(
            process,
            u32::try_from(APO_HELPER_TIMEOUT.as_millis()).unwrap_or(u32::MAX),
        )
    };
    if waited != windows::Win32::Foundation::WAIT_OBJECT_0 {
        log::warn!("APO helper did not finish within {:?}", APO_HELPER_TIMEOUT);
        // SAFETY: the process handle, closed once.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(process);
        }
        return ApoHelperResult::Timeout;
    }
    let mut exit = 0_u32;
    // SAFETY: `process` is open and `exit` is a local out-pointer.
    let read = unsafe { GetExitCodeProcess(process, &raw mut exit) };
    // SAFETY: the process handle, closed once.
    unsafe {
        let _ = windows::Win32::Foundation::CloseHandle(process);
    }
    if read.is_err() {
        log::warn!("APO helper: its exit code could not be read");
        return ApoHelperResult::Failed(1);
    }
    result_from_exit_code(i32::try_from(exit).unwrap_or(i32::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossfx_core::apo::PE_MACHINE_AMD64;

    fn sz_bytes(text: &str) -> Vec<u8> {
        encode_sz(text)
    }

    #[test]
    fn decode_sz_and_value_names_clsid_are_total() {
        assert_eq!(decode_sz(&sz_bytes("hello")), Some("hello".to_owned()));
        assert_eq!(decode_sz(&[0, 0]), Some(String::new()));
        assert_eq!(decode_sz(&[]), Some(String::new()));
        assert_eq!(decode_sz(&[1]), None);
        assert_eq!(decode_sz(&[b'a', 0, b'b']), None);
        assert_eq!(decode_dword(&[1, 0, 0, 0]), Some(1));
        assert_eq!(decode_dword(&[1, 0]), None);

        let sz = sz_bytes(&format!("  {}  ", CLSID_RENDER_APO.to_lowercase()));
        assert!(value_names_clsid(REG_SZ.0, &sz));
        assert!(!value_names_clsid(REG_DWORD.0, &[1, 0, 0, 0]));
        let other = sz_bytes("{62dc1a93-ae24-464c-a43e-452f824c4250}");
        assert!(!value_names_clsid(REG_SZ.0, &other));

        let mut multi: Vec<u8> = Vec::new();
        multi.extend(sz_bytes("{62dc1a93-ae24-464c-a43e-452f824c4250}"));
        multi.extend(sz_bytes(CLSID_RENDER_APO));
        multi.extend(0_u16.to_le_bytes()); // final empty string
        assert!(value_names_clsid(
            windows::Win32::System::Registry::REG_MULTI_SZ.0,
            &multi
        ));
        let mut none: Vec<u8> = Vec::new();
        none.extend(sz_bytes("{62dc1a93-ae24-464c-a43e-452f824c4250}"));
        none.extend(0_u16.to_le_bytes());
        assert!(!value_names_clsid(
            windows::Win32::System::Registry::REG_MULTI_SZ.0,
            &none
        ));
    }

    #[test]
    fn dll_check_requires_compiled_path_x64_and_existing_file() {
        let compiled = Path::new(r"C:\Program Files\CrossFX\crossfx_apo.dll");
        assert!(registered_dll_ok(
            Some(r"C:\Program Files\CrossFX\crossfx_apo.dll"),
            Some(compiled),
            |_| true
        ));
        assert!(registered_dll_ok(
            Some("\"c:\\program files\\crossfx\\CROSSFX_APO.DLL\""),
            Some(compiled),
            |_| true
        ));
        assert!(!registered_dll_ok(
            Some(r"C:\Windows\System32\other.dll"),
            Some(compiled),
            |_| true
        ));
        assert!(!registered_dll_ok(
            Some(compiled.to_str().unwrap()),
            Some(compiled),
            |_| false
        ));
        assert!(!registered_dll_ok(
            Some(compiled.to_str().unwrap()),
            None,
            |_| true
        ));
        assert!(!registered_dll_ok(None, Some(compiled), |_| true));
        // Real PE machine parse: a synthetic x64 header passes, ARM64/x86/non-PE fail.
        let mut header = vec![0_u8; 128];
        header[0..2].copy_from_slice(b"MZ");
        header[0x3c..0x40].copy_from_slice(&0x40_u32.to_le_bytes());
        header[0x40..0x44].copy_from_slice(b"PE\0\0");
        header[0x44..0x46].copy_from_slice(&PE_MACHINE_AMD64.to_le_bytes());
        assert_eq!(
            crossfx_core::apo::pe_machine_from_bytes(&header),
            Some(PE_MACHINE_AMD64)
        );
        for machine in [0xAA64_u16, 0x14C] {
            header[0x44..0x46].copy_from_slice(&machine.to_le_bytes());
            assert_ne!(
                crossfx_core::apo::pe_machine_from_bytes(&header),
                Some(PE_MACHINE_AMD64)
            );
        }
        header[0x40] = b'X';
        assert_eq!(crossfx_core::apo::pe_machine_from_bytes(&header), None);
        // Do not use `compiled` here: on a machine where 1.2 is installed the real DLL exists,
        // and an installed build is native x64. Test the missing-file case with a dead path.
        assert!(!crossfx_core::apo::dll_is_native_x64(Path::new(
            r"C:\Program Files\CrossFX\crossfx_apo_missing_for_test.dll"
        )));
    }

    #[test]
    fn capture_wake_is_one_shot_rate_limited_by_its_cooldown() {
        let t0 = std::time::Instant::now();
        assert!(capture_wake_due(None, t0), "the first wake is always due");
        assert!(
            !capture_wake_due(Some(t0), t0 + CAPTURE_WAKE_COOLDOWN / 2),
            "a wake inside the cooldown is skipped"
        );
        assert!(
            capture_wake_due(Some(t0), t0 + CAPTURE_WAKE_COOLDOWN),
            "the next wake after the cooldown is due"
        );
    }

    #[test]
    fn mode_record_decoding_hydrates_only_complete_records() {
        let at = 134_000_000_000_000_000_u64;
        let record = decode_mode_record(
            Some((REG_SZ.0, sz_bytes("auto"))),
            Some((REG_SZ.0, sz_bytes("cable"))),
            Some((REG_QWORD.0, at.to_le_bytes().to_vec())),
            Some((REG_SZ.0, sz_bytes("{0.0.1.0}.{mic}"))),
        )
        .expect("record");
        assert_eq!(record.audio_mode, "auto");
        assert_eq!(record.effective, "cable");
        assert_eq!(record.effective_at, at);
        assert_eq!(record.mic_apo_due, "{0.0.1.0}.{mic}");
        // A 1.1 record has no mic_apo_due: read as the empty string (not due).
        let old = decode_mode_record(
            Some((REG_SZ.0, sz_bytes("auto"))),
            Some((REG_SZ.0, sz_bytes("cable"))),
            Some((REG_QWORD.0, at.to_le_bytes().to_vec())),
            None,
        )
        .expect("old record");
        assert_eq!(old.mic_apo_due, "");
        // Missing or malformed values fail closed (None), never a half record.
        assert_eq!(
            decode_mode_record(
                Some((REG_SZ.0, sz_bytes("auto"))),
                Some((REG_SZ.0, sz_bytes("cable"))),
                None,
                None
            ),
            None
        );
        assert_eq!(
            decode_mode_record(
                Some((REG_DWORD.0, vec![1, 0, 0, 0])),
                Some((REG_SZ.0, sz_bytes("cable"))),
                Some((REG_QWORD.0, at.to_le_bytes().to_vec())),
                None
            ),
            None
        );
        assert_eq!(
            decode_mode_record(
                Some((REG_SZ.0, sz_bytes("auto"))),
                Some((REG_SZ.0, sz_bytes(""))),
                Some((REG_QWORD.0, at.to_le_bytes().to_vec())),
                Some((REG_DWORD.0, vec![1, 0, 0, 0])),
            ),
            None
        );
        assert_eq!(
            decode_mode_record(
                Some((REG_SZ.0, sz_bytes("auto"))),
                Some((REG_SZ.0, sz_bytes(""))),
                Some((REG_QWORD.0, at.to_le_bytes().to_vec())),
                Some((REG_SZ.0, sz_bytes(""))),
            )
            .map(|record| record.effective),
            Some(String::new())
        );
    }
}
