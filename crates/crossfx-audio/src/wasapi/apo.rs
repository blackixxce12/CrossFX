//! Windows 11 APO mode (design rev 4, 1.2.0): the read-only facts probe, the CAPX `User` and
//! `Volatile` property-store transport of the control blob, heartbeat and meters, the non-elevated
//! path U removal of a broken CLSID, and the pure engagement session state the engine drives.
//!
//! # What is where
//!
//! - **The facts probe** ([`probe_apo_facts`]): reads the Windows build, Smart App Control, the
//!   COM/DLL/AudioEngine registration, every eligible hardware render endpoint's `FxProperties`
//!   (composite EFX `,15` listing our CLSID, the context key, `Disable_SysFx`, effect packs) and
//!   the helper's readable `EngineState`. Read only, no elevation; the engine overlays its
//!   dynamic `load_failed` verdict and passes the result to the pure resolver
//!   [`crossfx_core::audio_mode::ApoFacts`].
//! - **CAPX transport** ([`write_apo_blob_with`], [`read_apo_heartbeat_with`],
//!   [`read_apo_meters_with`], [`read_apo_probe_with`]): the `User` store holds the versioned
//!   control blob (PID 2), the `Volatile` store the effect's heartbeat (PID 3), post-DSP meters
//!   (PID 4) and its word on a test sound (PID 5), all through
//!   `IAudioSystemEffectsPropertyStore` activated with the context GUID. Every HRESULT is
//!   checked; a short or malformed value decodes to `None`, never panics.
//! - **Path U** ([`remove_our_clsid_from_endpoint`]): a non-elevated removal of our CLSID from an
//!   endpoint's composite EFX list when the load verdict is negative (SEC-1), leaving every other
//!   value and list untouched; read back after the write.
//! - **The session** ([`ApoSession`]): pure state of the blob writer — generation, event counters,
//!   params and lease — tested without Windows.
//!
//! # What the effect plays
//!
//! In APO mode the output lane is off: the effect runs in Windows' audio engine on the real
//! device. Pass-through is bit-exact delayed pass-through at the Windows device volume (no gain
//! is added to it). The output calibration, the soft stop and the calibration window's sounds go
//! to the effect with the blob (`super::apo_stages`). The microphone lane is unchanged (a cable).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossfx_core::DeviceDirection;
use crossfx_core::apo::{
    APO_BLOB_MAX_LEN, APO_CAPTURE_BLOB_MAGIC, APO_CAPTURE_FMTID_U128, APO_CAPTURE_HEARTBEAT_LEN,
    APO_CAPTURE_HEARTBEAT_PID, APO_CAPTURE_METERS_LEN, APO_CAPTURE_METERS_PID,
    APO_CAPTURE_PARAMS_PID, APO_CAPTURE_RAW_HEARTBEAT_PID, APO_CAPTURE_RAW_METERS_PID,
    APO_CONTEXT_GUID, APO_CONTEXT_GUID_U128, APO_DEFAULT_ON, APO_DLL_NAME,
    APO_EVENT_RESET_FILTER_STATE, APO_EVENT_RESET_PROCESSED_TIME, APO_EVENT_RESET_SPECTRUM,
    APO_EVENT_REVERB_TAIL_MOVED, APO_EVENT_REVERB_TAIL_STOPPED, APO_EVENT_SLOTS, APO_HEARTBEAT_LEN,
    APO_HEARTBEAT_PID, APO_LEASE_MS, APO_METERS_LEN, APO_METERS_PID, APO_PARAMS_FMTID_U128,
    APO_PARAMS_PID, APO_PROBE_LEN, APO_PROBE_PID, APO_RENEW_MS, APO_SHIPPED, APO_STATE_KEY,
    ApoAckState, ApoCaptureMeters, ApoControlBlob, ApoHeartbeat, ApoMeters, ApoProbeStatus,
    ApoStages, CAPTURE_CLSID_LIST_PIDS, CLSID_CAPTURE_APO, CLSID_RENDER_APO, CaptureHeartbeats,
    HARDWARE_ENUMERATORS, PKEY_CAPTURE_CLSID_LISTS_FMTID, PKEY_CAPTURE_MFX_MODES,
    PKEY_COMPOSITE_FX_ENDPOINT, PKEY_COMPOSITE_MFX, PKEY_DISABLE_SYSFX, PKEY_EFX_MODES,
    PKEY_FX_ENDPOINT, WIN11_MIN_BUILD, capture_channels_in_scope, decode_apo_heartbeat,
    decode_apo_meters, decode_apo_probe, decode_capture_heartbeat, decode_capture_meters,
    encode_apo_blob, encode_capture_blob,
};
use crossfx_core::audio_mode::{ApoFacts, Edition, SelectedMicrophone};
use crossfx_core::fxvad::{self, DeviceFacts, RegValue};
use crossfx_core::messages::{DspEvent, DspParams, TailEnd};
use crossfx_core::microphone_fit::{MicrophoneFit, MicrophoneObstacle};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, PROPERTYKEY};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CoTaskMemAlloc, STGM_READ, STGM_READWRITE};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_DWORD, REG_MULTI_SZ,
    REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW,
};
use windows::Win32::System::SystemInformation::{GetSystemTimePreciseAsFileTime, GetTickCount64};
use windows::Win32::System::Variant::VT_BLOB;
use windows_core::{GUID, PCWSTR};

use super::com;
use super::driver;
use super::endpoints::Endpoint;

/// How often the engine's APO fast path wakes while APO mode is active and wants to process.
pub(crate) const APO_SYNC_PERIOD: Duration = Duration::from_millis(33);
/// How often the heartbeat is read from the CAPX `Volatile` store while APO is engaged.
pub(crate) const APO_HEARTBEAT_POLL: Duration = Duration::from_millis(200);
/// How often the post-DSP meters are read while APO is engaged (the visualizer's cadence).
pub(crate) const APO_METER_POLL: Duration = Duration::from_millis(100);
/// How often the read-only facts probe runs on the engine beat (and on [`RefreshApo`]).
pub(crate) const APO_PROBE_PERIOD: Duration = Duration::from_secs(1);
/// At most one parameter-only write per this interval; events and engage/disengage are immediate.
pub(crate) const APO_WRITE_MIN: Duration = Duration::from_millis(33);
/// A heartbeat written longer ago than this is stale (rev 4 R4-D39).
pub(crate) const APO_HEARTBEAT_FRESH_SECS: u64 = 5;
/// The ticks of [`APO_HEARTBEAT_FRESH_SECS`].
pub(crate) const APO_HEARTBEAT_FRESH_TICKS: u64 = APO_HEARTBEAT_FRESH_SECS * 10_000_000;
/// How long playback on the target may run without a fresh Processing heartbeat before the load
/// verdict is negative (rev 4 R4-D39; SEC-1 path U).
pub(crate) const APO_LOAD_TIMEOUT: Duration = Duration::from_secs(5);
/// How long leaving APO for a lane waits for the effect's disengage acknowledgement before it
/// starts the lane stream anyway (TECH-11).
pub(crate) const APO_DISENGAGE_WAIT: Duration = Duration::from_secs(2);
/// For how long a registration, an output's or a microphone's, is read as broken before path U takes
/// it off. The DLL is out of place for a moment while the helper puts a new one there, and
/// unreadable while an antivirus looks at it; only another administrator prompt brings a
/// registration back.
pub(crate) const BROKEN_CONFIRM: Duration = Duration::from_secs(30);
/// Readings farther apart than this, a second being the usual, are not in a row: the computer slept
/// between them.
pub(crate) const BROKEN_GAP: Duration = Duration::from_secs(5);
/// How far the helper's `BootId` may differ from the boot time computed from the current clock.
pub(crate) const BOOT_ID_TOLERANCE_TICKS: u64 = 120 * 10_000_000;

/// `PKEY_FX_EffectPackClsid` / `PKEY_FX_EffectPack_Enabled`: the active Windows effect pack.
const PKEY_FX_EFFECT_PACK_NAME: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},27";
const PKEY_FX_EFFECT_PACK_ENABLED: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},28";
/// `PKEY_Device_Combined`: a combined Bluetooth endpoint (`Properties` `{b3f8fa53-…},41`),
/// ineligible in 1.2.0 as in the helper (addendum "Eligibility/list rules").
const PKEY_COMBINED_BLUETOOTH: &str = "{b3f8fa53-0004-438e-9003-51a46e139bfc},41";
/// `PKEY_Device_Format` of a capture endpoint's `Properties` (the device format channels).
const PKEY_DEVICE_FORMAT: &str = "{f19f064d-082c-4e27-bc73-6882a1bb8e4c},0";
/// The capture endpoint root under `MMDevices\Audio`.
const CAPTURE_ROOT: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture";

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

/// A registry FX value as the helper reads it (`FxValue` in `crossfx-apo-setup`): absent,
/// wrong type/unreadable (malformed, fail closed), or present with its parsed value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum FxValue<T> {
    #[default]
    Absent,
    Malformed,
    Present(T),
}

/// One endpoint's registry facts needed for the helper's eligibility rules.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct EndpointRegData {
    combined_bluetooth: bool,
    has_fx_properties: bool,
    disable_sysfx: FxValue<u32>,
    effect_pack_active: FxValue<bool>,
    composite_efx: FxValue<Vec<String>>,
    single_efx: FxValue<Vec<String>>,
    efx_modes: FxValue<Vec<String>>,
    context_key: bool,
}

/// What the probe counts of one eligible endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProbeEndpointState {
    lists_clsid: bool,
    context: bool,
    enhancements_off: bool,
    effect_pack: bool,
}

/// Accumulated probe results over the eligible endpoints: runnable endpoints listing our CLSID
/// with their context key (targets), every listed endpoint (path U / residue), and those listed
/// without a context key. Kept pure so the mixed disabled/effect-pack and unlisted-runnable cases
/// can be tested without the registry.
#[derive(Debug, Default)]
struct ProbeSummary {
    eligible_endpoints: u32,
    disabled_endpoints: u32,
    pack_endpoints: u32,
    registered: Vec<String>,
    listed: Vec<String>,
    missing_context: Vec<String>,
    dropped: Vec<String>,
    any_context_key: bool,
}

impl ProbeSummary {
    fn add(&mut self, id: &str, state: ProbeEndpointState) {
        self.eligible_endpoints = self.eligible_endpoints.saturating_add(1);
        if state.enhancements_off {
            self.disabled_endpoints = self.disabled_endpoints.saturating_add(1);
        }
        if state.effect_pack {
            self.pack_endpoints = self.pack_endpoints.saturating_add(1);
        }
        if state.context {
            self.any_context_key = true;
        }
        if state.lists_clsid {
            self.listed.push(id.to_owned());
            if !state.context {
                self.missing_context.push(id.to_owned());
            }
        }
        let runnable = !state.enhancements_off && !state.effect_pack;
        if state.lists_clsid && state.context && runnable {
            self.registered.push(id.to_owned());
        }
        if !state.lists_clsid && state.context && runnable {
            self.dropped.push(id.to_owned());
        }
    }

    fn finish(mut self, env: ProbeEnvironment) -> ApoProbe {
        self.registered.sort();
        self.listed.sort();
        self.missing_context.sort();
        let enhancements_off =
            self.eligible_endpoints > 0 && self.disabled_endpoints == self.eligible_endpoints;
        let effect_pack =
            self.eligible_endpoints > 0 && self.pack_endpoints == self.eligible_endpoints;
        let facts = ApoFacts {
            shipped: APO_SHIPPED,
            windows_11: env.windows_11,
            arm64: env.arm64,
            installed: env.installed,
            smart_app_control: env.smart_app_control,
            outside_console: !env.console,
            eligible_endpoints: self.eligible_endpoints,
            // Usable registration requires at least one runnable (enhancements on, no effect
            // pack) eligible endpoint listing our CLSID with its context key and COM/DLL ok.
            // Disabled or effect-pack endpoints still count in `registration_present` below.
            registered: env.com_ok && !self.registered.is_empty(),
            registration_present: env.com_residue
                || env.com_ok
                || !self.listed.is_empty()
                || !self.missing_context.is_empty()
                || self.any_context_key
                || env.state_registered,
            enhancements_off,
            effect_pack,
            removed_by_user: env.removed_by_user,
            restart_pending: env.restart_pending,
            load_failed: false,
            default_on: APO_DEFAULT_ON,
        };
        ApoProbe {
            facts,
            registered: self.registered,
            listed: self.listed,
            missing_context: self.missing_context,
            dropped: self.dropped,
            com_ok: env.com_ok,
        }
    }
}

/// Machine-wide facts the probe reads once for [`ProbeSummary::finish`].
struct ProbeEnvironment {
    windows_11: bool,
    arm64: bool,
    installed: bool,
    smart_app_control: bool,
    console: bool,
    com_ok: bool,
    com_residue: bool,
    removed_by_user: bool,
    restart_pending: bool,
    state_registered: bool,
}

/// A registration that reads as broken, one reading after another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BrokenRegistration {
    /// What every device shares is broken, not only the keys of `ids`.
    pub(crate) everywhere: bool,
    pub(crate) ids: Vec<String>,
    since: Instant,
    /// The last reading that found it.
    last: Instant,
}

impl BrokenRegistration {
    /// The fault that a reading at `now` found, `before` being what the reading before it did, and
    /// whether it is another one than that: another fault has a time and an attempt of its own.
    pub(crate) fn read(
        before: Option<&Self>,
        everywhere: bool,
        ids: Vec<String>,
        now: Instant,
    ) -> (Self, bool) {
        let same = before.filter(|before| before.everywhere == everywhere && before.ids == ids);
        // In a row: a reading before the computer slept and one after it are two moments.
        let since = same
            .filter(|before| now.saturating_duration_since(before.last) <= BROKEN_GAP)
            .map_or(now, |before| before.since);
        let fault = Self {
            everywhere,
            ids,
            since,
            last: now,
        };
        (fault, same.is_none())
    }

    /// Whether it has lasted long enough to be no moment's.
    pub(crate) fn confirmed(&self) -> bool {
        self.last.saturating_duration_since(self.since) >= BROKEN_CONFIRM
    }
}

/// The facts probe's answer (plain data).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ApoProbe {
    /// The resolver's APO facts (with `load_failed = false`; the engine overlays its verdict).
    pub(crate) facts: ApoFacts,
    /// Eligible render endpoints that list our CLSID in composite EFX `,15` and have the context
    /// key; sorted. The engine targets one of these.
    pub(crate) registered: Vec<String>,
    /// Eligible render endpoints that list our CLSID in composite EFX `,15`, with or without the
    /// context key (enhancements off or an effect pack included); sorted. Path U removes our
    /// CLSID from all of these where the COM class or the DLL is broken.
    pub(crate) listed: Vec<String>,
    /// Listed endpoints that lack the CAPX context key (their registration is broken); sorted.
    pub(crate) missing_context: Vec<String>,
    /// Runnable endpoints with our context key that no longer list our CLSID: set up once, and
    /// taken off since by path U, which leaves the key, or by the maker's software.
    pub(crate) dropped: Vec<String>,
    /// The COM class, `AudioEngine` entry and compiled x64 DLL check passed for this probe:
    /// false means the COM/DLL registration itself is missing or wrong, not merely that no
    /// runnable endpoint lists the CLSID.
    pub(crate) com_ok: bool,
}

/// Current UTC wall-clock FILETIME (100 ns ticks since 1601).
pub(crate) fn now_filetime() -> u64 {
    // SAFETY: no arguments; writes a UTC FILETIME through the returned value.
    let ft = unsafe { GetSystemTimePreciseAsFileTime() };
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

/// The boot time as a UTC FILETIME computed from the wall clock and `GetTickCount64`, or `None`
/// when the arithmetic cannot be made.
fn current_boot_filetime() -> Option<u64> {
    let now = now_filetime();
    // SAFETY: no arguments.
    let up_ms = unsafe { GetTickCount64() };
    now.checked_sub(up_ms.checked_mul(10_000)?)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Whether `text` is a braced GUID `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}` (the helper's rule).
fn is_braced_guid(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 38 || bytes[0] != b'{' || bytes[37] != b'}' {
        return false;
    }
    bytes
        .iter()
        .enumerate()
        .take(37)
        .skip(1)
        .all(|(index, byte)| {
            if matches!(index, 9 | 14 | 19 | 24) {
                *byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

/// The endpoint ID's `{guid}` part, when it has a registry-safe shape.
fn endpoint_guid(endpoint_id: &str) -> Option<&str> {
    let (_, guid) = endpoint_id.rsplit_once('.')?;
    is_braced_guid(guid).then_some(guid)
}

fn parse_build_number(value: &RegValue) -> Option<u32> {
    match value {
        RegValue::Sz(text) => text.trim().parse().ok(),
        RegValue::Dword(number) => Some(*number),
        _ => None,
    }
}

fn windows_build() -> Option<u32> {
    com::registry_value(
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
        "CurrentBuildNumber",
    )
    .as_ref()
    .and_then(parse_build_number)
}

fn smart_app_control_enforcing() -> bool {
    matches!(
        com::registry_value(
            r"SYSTEM\CurrentControlSet\Control\CI\Policy",
            "VerifiedAndReputablePolicyState"
        ),
        Some(RegValue::Dword(1))
    )
}

/// Whether `HKLM\<key>` exists (read-only open).
#[allow(unsafe_code)]
fn registry_key_exists(key: &str) -> bool {
    let key = wide(key);
    let mut open = HKEY::default();
    // SAFETY: `key` is a NUL-terminated wide string that outlives the call; `open` is a local.
    let result = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            None,
            KEY_READ | KEY_WOW64_64KEY,
            &raw mut open,
        )
    };
    if result == ERROR_SUCCESS {
        // SAFETY: the key opened above, closed once.
        let _ = unsafe { RegCloseKey(open) };
        true
    } else {
        false
    }
}

/// Whether an endpoint is structurally eligible for the effect (pure part of the helper's
/// eligibility, rev 4 R4-D36/R4-D41 and addendum "Eligibility/list rules"): an active render
/// endpoint on one of the exact hardware enumerators, not a virtual device or combined Bluetooth
/// endpoint, and its parent devnode not classified as FxSound's driver. Registry facts
/// ([`EndpointRegData`]) are applied by [`probe_endpoint`].
pub(crate) fn is_eligible_endpoint(endpoint: &Endpoint) -> bool {
    if endpoint.direction != DeviceDirection::Output || endpoint.virtual_kind().is_some() {
        return false;
    }
    on_hardware_bus(&endpoint.enumerator) && !endpoint_is_fxsound_classified(endpoint)
}

fn on_hardware_bus(enumerator: &str) -> bool {
    let trimmed = enumerator.trim();
    !trimmed.is_empty()
        && HARDWARE_ENUMERATORS
            .iter()
            .any(|bus| bus.eq_ignore_ascii_case(trimmed))
}

fn endpoint_is_fxsound_classified(endpoint: &Endpoint) -> bool {
    let parent = endpoint.parent.as_ref();
    fxvad::classify(&DeviceFacts {
        service: parent.and_then(|parent| parent.service.as_deref()),
        hardware_ids: parent.map_or(&[], |parent| parent.hardware_ids.as_slice()),
        compatible_ids: parent.map_or(&[], |parent| parent.compatible_ids.as_slice()),
        friendly_name: &endpoint.friendly_name,
        adapter_name: &endpoint.interface_name,
        on_hardware_bus: on_hardware_bus(&endpoint.enumerator),
    })
    .is_some()
}

fn normalized_list(value: &FxValue<Vec<String>>) -> Result<Option<Vec<String>>, ()> {
    match value {
        FxValue::Absent => Ok(None),
        FxValue::Malformed => Err(()),
        FxValue::Present(raw) => {
            if raw.is_empty() {
                return Ok(None);
            }
            if raw.len() == 1 && raw[0].trim().is_empty() {
                return Ok(None);
            }
            let mut out = Vec::with_capacity(raw.len());
            for entry in raw {
                let trimmed = entry.trim();
                if trimmed.is_empty() || !is_braced_guid(trimmed) {
                    return Err(());
                }
                out.push(trimmed.to_owned());
            }
            Ok(Some(out))
        }
    }
}

fn parse_dword(raw: Result<Option<(REG_VALUE_TYPE, Vec<u8>)>, u32>) -> FxValue<u32> {
    match raw {
        Err(_) => FxValue::Malformed,
        Ok(None) => FxValue::Absent,
        Ok(Some((kind, bytes))) if kind == REG_DWORD && bytes.len() >= 4 => {
            let value = u32::from_le_bytes(bytes[..4].try_into().unwrap_or([0; 4]));
            FxValue::Present(value)
        }
        Ok(Some(_)) => FxValue::Malformed,
    }
}

fn read_list_value(raw: Result<Option<(REG_VALUE_TYPE, Vec<u8>)>, u32>) -> FxValue<Vec<String>> {
    match raw {
        Err(_) => FxValue::Malformed,
        Ok(None) => FxValue::Absent,
        Ok(Some((kind, bytes))) if kind == REG_MULTI_SZ || kind == REG_SZ => {
            match parse_reg_strings(kind, &bytes) {
                Some(mut list) => {
                    if kind == REG_SZ {
                        list = list
                            .into_iter()
                            .map(|text| {
                                if text.trim().is_empty() {
                                    String::new()
                                } else {
                                    text
                                }
                            })
                            .collect();
                    }
                    FxValue::Present(list)
                }
                None => FxValue::Malformed,
            }
        }
        Ok(Some(_)) => FxValue::Malformed,
    }
}

/// `Disable_SysFx`: `FxProperties` first, then the endpoint `Properties` key when absent there
/// (addendum; correction 2).
fn read_disable_sysfx(
    from_fx: Result<Option<(REG_VALUE_TYPE, Vec<u8>)>, u32>,
    from_props: Result<Option<(REG_VALUE_TYPE, Vec<u8>)>, u32>,
) -> FxValue<u32> {
    match parse_dword(from_fx) {
        FxValue::Absent => parse_dword(from_props),
        other => other,
    }
}

/// The effect pack is active when its name value (`,27`) is present and its enabled value (`,28`)
/// is `1`; absent `,28` reads as enabled `false` (the helper's rule).
fn read_effect_pack(
    name: Result<Option<(REG_VALUE_TYPE, Vec<u8>)>, u32>,
    enabled: Result<Option<(REG_VALUE_TYPE, Vec<u8>)>, u32>,
) -> FxValue<bool> {
    match name {
        Err(_) => FxValue::Malformed,
        Ok(None) => FxValue::Absent,
        Ok(Some(_)) => match enabled {
            Err(_) => FxValue::Malformed,
            Ok(None) => FxValue::Present(false),
            Ok(Some((kind, bytes))) if kind == REG_DWORD && bytes.len() >= 4 => {
                let value = u32::from_le_bytes(bytes[..4].try_into().unwrap_or([0; 4]));
                FxValue::Present(value == 1)
            }
            Ok(Some(_)) => FxValue::Malformed,
        },
    }
}

/// Whether the machine has a CLSID registered under `HKLM\SOFTWARE\Classes\CLSID` (the helper's
/// copy bound for a single-only list).
fn machine_clsid_registered(clsid: &str) -> bool {
    if !is_braced_guid(clsid) {
        return false;
    }
    let path = format!(r"SOFTWARE\Classes\CLSID\{clsid}\InprocServer32");
    matches!(reg_open_read(&path), Ok(Some(_)))
}

/// Whether the endpoint's composite EFX list `,15` names our CLSID (as read afresh from the
/// registry; used by the guard's scan and path U).
fn endpoint_lists_clsid(endpoint_id: &str) -> bool {
    let Some(guid) = endpoint_guid(endpoint_id) else {
        return false;
    };
    let fx_path = format!(r"{}\Render\{guid}\FxProperties", com::endpoints_key());
    let Ok(Some(key)) = reg_open_read(&fx_path) else {
        return false;
    };
    match read_list_value(query_raw(key.0, PKEY_COMPOSITE_FX_ENDPOINT)) {
        FxValue::Present(list) => list
            .iter()
            .any(|entry| entry.trim().eq_ignore_ascii_case(CLSID_RENDER_APO)),
        _ => false,
    }
}

/// Whether the endpoint's CAPX context key exists.
fn endpoint_has_context(endpoint_id: &str) -> bool {
    let Some(guid) = endpoint_guid(endpoint_id) else {
        return false;
    };
    let path = format!(
        r"{}\Render\{guid}\FxProperties\{APO_CONTEXT_GUID}",
        com::endpoints_key()
    );
    matches!(reg_open_read(&path), Ok(Some(_)))
}

/// Read the endpoint's registry facts once (read only; errors fail closed like the helper).
fn read_endpoint_registry(endpoint_id: &str) -> Option<EndpointRegData> {
    let guid = endpoint_guid(endpoint_id)?;
    let base = format!(r"{}\Render\{guid}", com::endpoints_key());
    let props_path = format!(r"{base}\Properties");
    let fx_path = format!(r"{base}\FxProperties");
    let props_open = reg_open_read(&props_path);
    let combined_bluetooth = match &props_open {
        Ok(None) => false,
        Ok(Some(key)) => match query_raw(key.0, PKEY_COMBINED_BLUETOOTH) {
            Ok(Some(_)) => true,
            Ok(None) => false,
            Err(_) => true,
        },
        Err(_) => true,
    };
    let fx_open = reg_open_read(&fx_path);
    let has_fx_properties = matches!(&fx_open, Ok(Some(_)));
    let props_query = |name: &str| -> Result<Option<(REG_VALUE_TYPE, Vec<u8>)>, u32> {
        match &props_open {
            Ok(Some(key)) => query_raw(key.0, name),
            Ok(None) => Ok(None),
            Err(code) => Err(*code),
        }
    };
    let fx_query = |name: &str| -> Result<Option<(REG_VALUE_TYPE, Vec<u8>)>, u32> {
        match &fx_open {
            Ok(Some(key)) => query_raw(key.0, name),
            Ok(None) => Ok(None),
            Err(code) => Err(*code),
        }
    };
    let (disable_sysfx, effect_pack_active, composite_efx, single_efx, efx_modes) =
        if has_fx_properties {
            let disable = read_disable_sysfx(
                fx_query(PKEY_DISABLE_SYSFX),
                props_query(PKEY_DISABLE_SYSFX),
            );
            let effect_pack = read_effect_pack(
                fx_query(PKEY_FX_EFFECT_PACK_NAME),
                fx_query(PKEY_FX_EFFECT_PACK_ENABLED),
            );
            let composite = read_list_value(fx_query(PKEY_COMPOSITE_FX_ENDPOINT));
            let single = read_list_value(fx_query(PKEY_FX_ENDPOINT));
            let modes = read_list_value(fx_query(PKEY_EFX_MODES));
            (disable, effect_pack, composite, single, modes)
        } else {
            (
                FxValue::Absent,
                FxValue::Absent,
                FxValue::Absent,
                FxValue::Absent,
                FxValue::Absent,
            )
        };
    let context_key = matches!(
        reg_open_read(&format!(r"{fx_path}\{APO_CONTEXT_GUID}")),
        Ok(Some(_))
    );
    Some(EndpointRegData {
        combined_bluetooth,
        has_fx_properties,
        disable_sysfx,
        effect_pack_active,
        composite_efx,
        single_efx,
        efx_modes,
        context_key,
    })
}

/// Apply the helper's eligibility and list rules to one endpoint and its registry facts. `None`
/// when the helper refuses the endpoint structurally (not hardware, FxSound driver, combined
/// Bluetooth, missing/malformed `FxProperties`, malformed lists, a modes list without DEFAULT, a
/// composite vendor list without modes, or a single-only list failing the copy bound).
/// `enhancements_off` and `effect_pack` are reported as states of a counted eligible endpoint so
/// the selector's reasons stay reachable (addendum).
fn probe_endpoint(
    endpoint: &Endpoint,
    data: &EndpointRegData,
    machine_registered: &mut dyn FnMut(&str) -> bool,
) -> Option<ProbeEndpointState> {
    if !is_eligible_endpoint(endpoint) || data.combined_bluetooth || !data.has_fx_properties {
        return None;
    }
    let disable = match &data.disable_sysfx {
        FxValue::Malformed => return None,
        FxValue::Present(value) => *value,
        FxValue::Absent => 0,
    };
    let pack = match &data.effect_pack_active {
        FxValue::Malformed => return None,
        FxValue::Present(active) => *active,
        FxValue::Absent => false,
    };
    let enhancements_off = disable == 1;
    // Read the composite list even when enhancements are off or an effect pack is active: the
    // helper reports those states before judging the lists, but the selector still has to know
    // that our CLSID is listed (residue for «Удалить APO…» and path U).
    let listed_early = normalized_list(&data.composite_efx)
        .ok()
        .flatten()
        .is_some_and(|list| {
            list.iter()
                .any(|entry| entry.eq_ignore_ascii_case(CLSID_RENDER_APO))
        });
    if enhancements_off || pack {
        // Counted as an eligible endpoint in that state, never targetable.
        return Some(ProbeEndpointState {
            lists_clsid: listed_early,
            context: data.context_key,
            enhancements_off,
            effect_pack: pack,
        });
    }
    let composite = normalized_list(&data.composite_efx).ok()?;
    let single = normalized_list(&data.single_efx).ok()?;
    let modes = normalized_list(&data.efx_modes).ok()?;
    if let Some(modes) = &modes
        && !modes
            .iter()
            .any(|mode| mode.eq_ignore_ascii_case(crossfx_core::apo::MODE_DEFAULT))
    {
        return None;
    }
    let lists_clsid = composite.as_ref().is_some_and(|list| {
        list.iter()
            .any(|entry| entry.eq_ignore_ascii_case(CLSID_RENDER_APO))
    });
    if let Some(composite) = &composite {
        let has_vendor = composite
            .iter()
            .any(|entry| !entry.eq_ignore_ascii_case(CLSID_RENDER_APO));
        if modes.is_none() && has_vendor {
            return None;
        }
    } else if let Some(single) = &single {
        for entry in single
            .iter()
            .filter(|entry| !entry.eq_ignore_ascii_case(CLSID_RENDER_APO))
        {
            if !machine_registered(entry) {
                return None;
            }
        }
    }
    Some(ProbeEndpointState {
        lists_clsid,
        context: data.context_key,
        enhancements_off: false,
        effect_pack: false,
    })
}

/// The compiled-in DLL location: `<Program Files>\CrossFX\crossfx_apo.dll`, from the known-folder
/// API (never an environment variable an unelevated caller could set).
fn installed_dll_path() -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    use windows_core::PWSTR;
    // SAFETY: a known folder id and no token; the returned string is ours to free once copied.
    let path: PWSTR =
        unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None) }.ok()?;
    // SAFETY: a NUL-terminated wide string the call allocated; freed once on every path.
    let text = unsafe { path.to_string() };
    // SAFETY: allocated by the shell with the COM allocator, freed once.
    unsafe { CoTaskMemFree(Some(path.0.cast_const().cast())) };
    let text = text.ok()?;
    Some(
        PathBuf::from(text)
            .join(crossfx_core::identity::PRODUCT)
            .join(APO_DLL_NAME),
    )
}

/// Pure seam of [`com_registration_ok`]: the recorded `InprocServer32` default must name the
/// compiled DLL case-insensitively, the DLL check must pass (present, PE x64) and the
/// `AudioEngine` key must exist. Anything missing fails closed.
fn com_registration_ok_with(
    recorded: Option<&str>,
    compiled: &Path,
    audio_engine_present: bool,
    dll_ok: impl FnOnce(&Path) -> bool,
) -> bool {
    audio_engine_present
        && recorded
            .is_some_and(|recorded| crossfx_core::apo::inproc_matches_compiled(recorded, compiled))
        && dll_ok(compiled)
}

/// Whether the COM class, its recorded DLL (the compiled `crossfx_apo.dll` of the x64 PE
/// machine) and the `AudioEngine` registration are present.
fn com_registration_ok() -> bool {
    let inproc_key = format!(r"SOFTWARE\Classes\CLSID\{CLSID_RENDER_APO}\InprocServer32");
    let recorded = match com::registry_value(&inproc_key, "") {
        Some(RegValue::Sz(path)) => Some(path),
        _ => None,
    };
    let audio_engine =
        format!(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{CLSID_RENDER_APO}");
    let audio_engine_present = registry_key_exists(&audio_engine);
    let Some(compiled) = installed_dll_path() else {
        return false;
    };
    com_registration_ok_with(
        recorded.as_deref(),
        &compiled,
        audio_engine_present,
        crossfx_core::apo::dll_is_native_x64,
    )
}

/// Whether any COM class or `AudioEngine` key for our CLSID is still present: registration
/// residue kept for the selector's «Удалить APO…» when no endpoint is currently runnable.
fn com_registration_residue() -> bool {
    registry_key_exists(&format!(r"SOFTWARE\Classes\CLSID\{CLSID_RENDER_APO}"))
        || registry_key_exists(&format!(
            r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{CLSID_RENDER_APO}"
        ))
}

/// The helper's readable state: `(removed_by_user, restart_pending, registered)`.
fn engine_state_facts() -> (bool, bool, bool) {
    let key = APO_STATE_KEY;
    let flag = |name: &str| {
        matches!(
            com::registry_value(key, name),
            Some(RegValue::Dword(value)) if value == 1
        )
    };
    let removed_by_user = flag("RemovedByUser");
    let registered = flag("Registered");
    let pending = flag("RestartPending");
    let restart_pending = registered && pending && {
        let boot_id = match com::registry_value(key, "BootId") {
            Some(RegValue::Qword(value)) if value != 0 => Some(value),
            _ => None,
        };
        match (boot_id, current_boot_filetime()) {
            (Some(boot_id), Some(now_boot)) => {
                boot_id.abs_diff(now_boot) <= BOOT_ID_TOLERANCE_TICKS
            }
            // Either side unknown: the flag still says pending.
            _ => true,
        }
    };
    (removed_by_user, restart_pending, registered)
}

/// Whether the helper's separate capture pending flag is active for the current Audiosrv
/// instance and boot: the stored zero pid/boot counts as unknown (conservative pending); when
/// stored they must equal the current service process / boot marker.
#[must_use]
pub(crate) const fn capture_pending_matches(
    pending: bool,
    stored_pid: u32,
    stored_boot: u64,
    current_pid: Option<u32>,
    current_boot: Option<u64>,
) -> bool {
    if !pending {
        return false;
    }
    let pid_matches = match (stored_pid, current_pid) {
        (0, _) => true,
        (stored, Some(current)) => stored == current,
        (_, None) => true,
    };
    let boot_matches = match (stored_boot, current_boot) {
        (0, _) => true,
        (stored, Some(current)) => stored.abs_diff(current) <= BOOT_ID_TOLERANCE_TICKS,
        (_, None) => true,
    };
    pid_matches && boot_matches
}

/// Current `Audiosrv` process id, read-only through the service manager.
#[allow(unsafe_code)]
pub(crate) fn current_audiosrv_pid() -> Option<u32> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx, SC_MANAGER_CONNECT,
        SC_STATUS_PROCESS_INFO, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS_PROCESS,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId};
    let _ = (GetCurrentProcess, GetCurrentProcessId, CloseHandle);
    let manager = unsafe { OpenSCManagerW(None, None, SC_MANAGER_CONNECT) }.ok()?;
    let service =
        unsafe { OpenServiceW(manager, windows_core::w!("Audiosrv"), SERVICE_QUERY_STATUS) };
    unsafe {
        let _ = CloseServiceHandle(manager);
    }
    let service = service.ok()?;
    let mut buffer = [0_u8; std::mem::size_of::<SERVICE_STATUS_PROCESS>()];
    let mut needed = 0_u32;
    let result = unsafe {
        QueryServiceStatusEx(
            service,
            SC_STATUS_PROCESS_INFO,
            Some(&mut buffer),
            &raw mut needed,
        )
    };
    unsafe {
        let _ = CloseServiceHandle(service);
    }
    result.ok()?;
    // SAFETY: `buffer` is as long as SERVICE_STATUS_PROCESS, plain integers any bytes are valid for,
    // and was filled by the query; a byte array has no alignment of its own, hence the unaligned
    // read of a copy.
    let info = unsafe {
        buffer
            .as_ptr()
            .cast::<SERVICE_STATUS_PROCESS>()
            .read_unaligned()
    };
    (info.dwCurrentState == SERVICE_RUNNING && info.dwProcessId != 0).then_some(info.dwProcessId)
}

/// The helper's separate capture pending flag (`CaptureRestartPending`, keyed to
/// `CaptureAudiosrvPid`/`CaptureBootId`), read-only.
fn capture_engine_restart_pending() -> bool {
    let key = APO_STATE_KEY;
    let pending = matches!(
        com::registry_value(key, "CaptureRestartPending"),
        Some(RegValue::Dword(value)) if value == 1
    );
    let stored_pid = match com::registry_value(key, "CaptureAudiosrvPid") {
        Some(RegValue::Dword(value)) => value,
        _ => 0,
    };
    let stored_boot = match com::registry_value(key, "CaptureBootId") {
        Some(RegValue::Qword(value)) => value,
        _ => 0,
    };
    capture_pending_matches(
        pending,
        stored_pid,
        stored_boot,
        current_audiosrv_pid(),
        current_boot_filetime(),
    )
}

/// Probe the APO's facts, read only (module docs).
pub(crate) fn probe_apo_facts(
    endpoints: &[Endpoint],
    install: &driver::InstallFacts,
    console: bool,
) -> ApoProbe {
    let windows_11 = windows_build().is_some_and(|build| build >= WIN11_MIN_BUILD);
    let installed = matches!(install.edition, Edition::Setup | Edition::Msi);
    let smart_app_control = smart_app_control_enforcing();
    let com_ok = com_registration_ok();
    let com_residue = com_registration_residue();
    let (removed_by_user, restart_pending, state_registered) = engine_state_facts();
    let env = ProbeEnvironment {
        windows_11,
        arm64: install.arm64,
        installed,
        smart_app_control,
        console,
        com_ok,
        com_residue,
        removed_by_user,
        restart_pending,
        state_registered,
    };
    let mut summary = ProbeSummary::default();
    let mut machine_registered = |clsid: &str| machine_clsid_registered(clsid);
    for endpoint in endpoints
        .iter()
        .filter(|endpoint| is_eligible_endpoint(endpoint))
    {
        let Some(data) = read_endpoint_registry(&endpoint.id) else {
            continue;
        };
        let Some(state) = probe_endpoint(endpoint, &data, &mut machine_registered) else {
            continue;
        };
        summary.add(&endpoint.id, state);
    }
    summary.finish(env)
}

// -------------------------------------------------------------------------------------------------
// Capture APO ("CrossFX microphone"): read-only facts probe and eligibility
// -------------------------------------------------------------------------------------------------

fn normalized_fx_list(value: FxValue<Vec<String>>) -> FxValue<Vec<String>> {
    match value {
        FxValue::Malformed => FxValue::Malformed,
        other => match normalized_list(&other) {
            Ok(None) => FxValue::Absent,
            Ok(Some(list)) => FxValue::Present(list),
            Err(()) => FxValue::Malformed,
        },
    }
}

/// Read a capture endpoint's `Properties`/`FxProperties` facts once (read only; errors fail
/// closed like the helper).
fn read_capture_registry(endpoint_id: &str) -> Option<CaptureRegData> {
    let guid = endpoint_guid(endpoint_id)?;
    let base = format!(r"{CAPTURE_ROOT}\{guid}");
    let props_path = format!(r"{base}\Properties");
    let fx_path = format!(r"{base}\FxProperties");
    let props_open = reg_open_read(&props_path);
    let combined_bluetooth = match &props_open {
        Ok(None) => false,
        Ok(Some(key)) => match query_raw(key.0, PKEY_COMBINED_BLUETOOTH) {
            Ok(None) => false,
            Ok(Some(_)) | Err(_) => true,
        },
        Err(_) => true,
    };
    let fx_open = reg_open_read(&fx_path);
    let has_fx_properties = matches!(&fx_open, Ok(Some(_)));
    let props_query = |name: &str| -> Result<Option<(REG_VALUE_TYPE, Vec<u8>)>, u32> {
        match &props_open {
            Ok(Some(key)) => query_raw(key.0, name),
            Ok(None) => Ok(None),
            Err(code) => Err(*code),
        }
    };
    let fx_query = |name: &str| -> Result<Option<(REG_VALUE_TYPE, Vec<u8>)>, u32> {
        match &fx_open {
            Ok(Some(key)) => query_raw(key.0, name),
            Ok(None) => Ok(None),
            Err(code) => Err(*code),
        }
    };
    if !has_fx_properties {
        return Some(CaptureRegData {
            combined_bluetooth,
            has_fx_properties: false,
            ..CaptureRegData::default()
        });
    }
    let disable_sysfx = read_disable_sysfx(
        fx_query(PKEY_DISABLE_SYSFX),
        props_query(PKEY_DISABLE_SYSFX),
    );
    let read_pack_sz = |name: &str| -> FxValue<String> {
        match fx_query(name) {
            Err(_) => FxValue::Malformed,
            Ok(None) => FxValue::Absent,
            Ok(Some((kind, bytes))) if kind == REG_SZ => match parse_reg_strings(REG_SZ, &bytes) {
                Some(list) => FxValue::Present(list.first().cloned().unwrap_or_default()),
                None => FxValue::Malformed,
            },
            Ok(Some(_)) => FxValue::Malformed,
        }
    };
    let pack_name = read_pack_sz(PKEY_FX_EFFECT_PACK_NAME);
    let association = read_pack_sz(crossfx_core::apo::PKEY_CAPTURE_EFFECT_PACK_ASSOCIATION);
    let enabled = match fx_query(PKEY_FX_EFFECT_PACK_ENABLED) {
        Err(_) => FxValue::Malformed,
        Ok(None) => FxValue::Absent,
        Ok(Some((kind, bytes))) if kind == REG_DWORD && bytes.len() >= 4 => {
            let value = u32::from_le_bytes(bytes[..4].try_into().unwrap_or([0; 4]));
            FxValue::Present(value == 1)
        }
        Ok(Some(_)) => FxValue::Malformed,
    };
    let (effect_pack_name, effect_pack_active) = match (pack_name, association, enabled) {
        (FxValue::Malformed, _, _) | (_, FxValue::Malformed, _) => {
            (FxValue::Malformed, FxValue::Malformed)
        }
        (FxValue::Absent, FxValue::Absent, active) => (FxValue::Absent, active),
        (FxValue::Absent, FxValue::Present(link), FxValue::Absent) => {
            (FxValue::Present(link), FxValue::Present(true))
        }
        (FxValue::Absent, FxValue::Present(link), active) => (FxValue::Present(link), active),
        (FxValue::Present(name), _, FxValue::Absent) => {
            // An active-effect name without an explicit Enabled=0 is fail-closed: the pack is
            // treated as enabled (only the exact Voice Clarity allowlist passes).
            (FxValue::Present(name), FxValue::Present(true))
        }
        (FxValue::Present(name), _, active) => (FxValue::Present(name), active),
    };
    let mut clsid_lists = Vec::with_capacity(CAPTURE_CLSID_LIST_PIDS.len());
    for pid in CAPTURE_CLSID_LIST_PIDS {
        let name = format!("{PKEY_CAPTURE_CLSID_LISTS_FMTID},{pid}");
        let value = normalized_fx_list(read_list_value(fx_query(&name)));
        clsid_lists.push((pid, value));
    }
    let capture_modes = normalized_fx_list(read_list_value(fx_query(PKEY_CAPTURE_MFX_MODES)));
    let capture_modes_well_formed = match &capture_modes {
        FxValue::Absent => true,
        FxValue::Malformed => false,
        FxValue::Present(list) => {
            list.is_empty()
                || (list.iter().all(|mode| is_braced_guid(mode))
                    && list
                        .iter()
                        .any(|mode| mode.eq_ignore_ascii_case(crossfx_core::apo::MODE_DEFAULT)))
        }
    };
    let raw_listed = modes_may_name_raw(&capture_modes);
    let format_channels = match props_query(PKEY_DEVICE_FORMAT) {
        Err(_) => FxValue::Malformed,
        Ok(None) => FxValue::Absent,
        Ok(Some((kind, bytes))) if kind == windows::Win32::System::Registry::REG_BINARY => {
            match capture_format_channels(&bytes) {
                Some(channels) => FxValue::Present(channels),
                None => FxValue::Malformed,
            }
        }
        Ok(Some(_)) => FxValue::Malformed,
    };
    let context_key = matches!(
        reg_open_read(&format!(r"{fx_path}\{APO_CONTEXT_GUID}")),
        Ok(Some(_))
    );
    Some(CaptureRegData {
        combined_bluetooth,
        has_fx_properties,
        disable_sysfx,
        effect_pack_name,
        effect_pack_active,
        clsid_lists,
        capture_modes_well_formed,
        raw_listed,
        format_channels,
        context_key,
    })
}

/// Whether a microphone's mode list gives the effects of its composite list the RAW streams as
/// well: it names RAW, whoever put it there (the user's choice in the effect's options, or the
/// maker's own modes kept "beside"). With no list, or an empty one, which modes Windows takes is
/// not known, and RAW may be one of them.
fn modes_may_name_raw(modes: &FxValue<Vec<String>>) -> bool {
    match modes {
        FxValue::Absent => true,
        FxValue::Malformed => false,
        FxValue::Present(list) => {
            list.is_empty()
                || list
                    .iter()
                    .any(|mode| mode.eq_ignore_ascii_case(crossfx_core::apo::MODE_RAW))
        }
    }
}

/// What a microphone's effect lists say: `(malformed, foreign, ours)`.
///
/// `ours`: the composite MFX list names CrossFX's effect once and first, the place the helper
/// gives it (`crossfx_core::apo_vendor`), and nothing else names it. The maker's effects may then
/// stand behind it or in the other lists: the user agreed to that, "beside" or "instead", and
/// Windows runs ours all the same. `foreign`: others' effects with no such set-up of ours.
fn capture_lists_state(data: &CaptureRegData) -> (bool, bool, bool) {
    let mut malformed = false;
    let mut others = false;
    let mut placed = false;
    let mut misplaced = false;
    for (pid, value) in &data.clsid_lists {
        let list = match value {
            FxValue::Absent => continue,
            FxValue::Malformed => {
                malformed = true;
                continue;
            }
            FxValue::Present(list) => list,
        };
        let is_ours = |entry: &String| entry.eq_ignore_ascii_case(CLSID_CAPTURE_APO);
        let times = list.iter().filter(|entry| is_ours(entry)).count();
        others |= list.len() > times;
        if *pid == 14 && times == 1 && list.first().is_some_and(is_ours) {
            placed = true;
        } else {
            // Twice, behind another effect, or in a list CrossFX never writes.
            misplaced |= times > 0;
        }
    }
    let ours = placed && !misplaced;
    (malformed, misplaced || (others && !ours), ours)
}

/// What keeps the effect off a microphone whatever Windows keeps about its effects: the device
/// itself. The buses are [`HARDWARE_ENUMERATORS`], the helper's list too: `SOUNDWIRE` (Microsoft's
/// own SDCA class driver makes the microphones of new laptops there) and AMD's `ACP` are not on it,
/// for nothing of Microsoft's says that Windows runs another program's composite effect on them.
fn device_obstacle(endpoint: &Endpoint) -> Option<MicrophoneObstacle> {
    if endpoint_is_fxsound_classified(endpoint) {
        Some(MicrophoneObstacle::Virtual)
    } else if !on_hardware_bus(&endpoint.enumerator) {
        Some(MicrophoneObstacle::of_bus(&endpoint.enumerator))
    } else if endpoint
        .parent
        .as_ref()
        .is_some_and(|parent| !parent.working)
    {
        Some(MicrophoneObstacle::DriverNotWorking)
    } else {
        None
    }
}

/// Evaluate one capture endpoint's eligibility and list state (fail closed, mirroring the
/// helper's `evaluate_capture`).
fn evaluate_capture_endpoint(endpoint: &Endpoint, data: &CaptureRegData) -> CaptureEndpointEval {
    if endpoint.direction != DeviceDirection::Input {
        return CaptureEndpointEval::refused("ineligible", MicrophoneObstacle::Virtual);
    }
    if let Some(obstacle) = device_obstacle(endpoint) {
        return CaptureEndpointEval::refused("ineligible", obstacle);
    }
    let (malformed, foreign, ours) = capture_lists_state(data);
    let listed = data.has_fx_properties && !data.combined_bluetooth && ours;
    let context = data.context_key;
    let mut eval = CaptureEndpointEval {
        reason: None,
        obstacle: None,
        listed,
        context,
        missing_context: listed && !context,
        registered: false,
    };
    if data.combined_bluetooth || !data.has_fx_properties {
        eval.reason = Some("ineligible");
        eval.obstacle = Some(if data.combined_bluetooth {
            MicrophoneObstacle::CombinedBluetooth
        } else {
            MicrophoneObstacle::NoEffectSettings
        });
        eval.listed = false;
        eval.missing_context = false;
        return eval;
    }
    if malformed || foreign {
        eval.reason = Some("vendor_effects");
        eval.obstacle = Some(if malformed {
            MicrophoneObstacle::Unreadable
        } else {
            MicrophoneObstacle::VendorEffects
        });
        return eval;
    }
    match data.disable_sysfx {
        FxValue::Malformed => {
            eval.reason = Some("ineligible");
            eval.obstacle = Some(MicrophoneObstacle::Unreadable);
            return eval;
        }
        FxValue::Present(1) => {
            eval.reason = Some("enhancements_off");
            eval.obstacle = Some(MicrophoneObstacle::EnhancementsOff);
            return eval;
        }
        _ => {}
    }
    match (&data.effect_pack_active, &data.effect_pack_name) {
        (FxValue::Malformed, _) | (_, FxValue::Malformed) => {
            eval.reason = Some("effect_pack");
            eval.obstacle = Some(MicrophoneObstacle::Unreadable);
            return eval;
        }
        (FxValue::Present(true), FxValue::Present(name)) => {
            if !crossfx_core::apo::is_windows_default_mic_pack(name) {
                eval.reason = Some("effect_pack");
                eval.obstacle = Some(MicrophoneObstacle::EffectPack);
                return eval;
            }
        }
        (FxValue::Present(true), FxValue::Absent) => {
            eval.reason = Some("effect_pack");
            eval.obstacle = Some(MicrophoneObstacle::EffectPack);
            return eval;
        }
        (FxValue::Absent | FxValue::Present(false), _) => {}
    }
    match data.format_channels {
        FxValue::Malformed | FxValue::Absent => {
            eval.reason = Some("device_format");
            eval.obstacle = Some(MicrophoneObstacle::DeviceFormat);
            return eval;
        }
        FxValue::Present(channels) if !capture_channels_in_scope(channels) => {
            eval.reason = Some("device_format");
            eval.obstacle = Some(MicrophoneObstacle::DeviceFormat);
            return eval;
        }
        FxValue::Present(_) => {}
    }
    if !data.capture_modes_well_formed {
        eval.reason = Some("ineligible");
        eval.obstacle = Some(MicrophoneObstacle::Unreadable);
        return eval;
    }
    eval.registered = eval.listed && eval.context;
    eval
}

fn capture_com_registration_ok() -> bool {
    let inproc_key = format!(r"SOFTWARE\Classes\CLSID\{CLSID_CAPTURE_APO}\InprocServer32");
    let recorded = match com::registry_value(&inproc_key, "") {
        Some(RegValue::Sz(path)) => Some(path),
        _ => None,
    };
    let audio_engine =
        format!(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{CLSID_CAPTURE_APO}");
    let audio_engine_present = registry_key_exists(&audio_engine);
    let Some(compiled) = installed_dll_path() else {
        return false;
    };
    com_registration_ok_with(
        recorded.as_deref(),
        &compiled,
        audio_engine_present,
        crossfx_core::apo::dll_is_native_x64,
    )
}

/// Probe the capture APO facts, read only (plan 3.1; mirror of [`probe_apo_facts`] for capture
/// endpoints): every structurally eligible capture endpoint's list/context state, the selected
/// microphone's eligibility and RAW support, and the capture COM/DLL registration.
pub(crate) fn probe_capture_facts(
    enumerator: &com::Enumerator,
    endpoints: &[Endpoint],
    selected_id: Option<&str>,
    console: bool,
    install: &driver::InstallFacts,
) -> super::capture_apo::CaptureProbe {
    use super::raw::RawSupport;

    let windows_11 = windows_build().is_some_and(|build| build >= WIN11_MIN_BUILD);
    let smart_app_control = smart_app_control_enforcing();
    let arm64 = install.arm64;
    let installed = matches!(install.edition, Edition::Setup | Edition::Msi);
    let com_ok = capture_com_registration_ok();
    let restart_pending = capture_engine_restart_pending();
    let mut listed = Vec::new();
    let mut registered = Vec::new();
    let mut missing_context = Vec::new();
    let mut microphones = Vec::new();
    for endpoint in endpoints
        .iter()
        .filter(|endpoint| endpoint.direction == DeviceDirection::Input)
    {
        let mut fit = MicrophoneFit {
            endpoint: endpoint.id.clone(),
            name: endpoint.friendly_name.clone(),
            obstacle: device_obstacle(endpoint),
        };
        if fit.obstacle.is_some() {
            microphones.push(fit);
            continue;
        }
        let Some(data) = read_capture_registry(&endpoint.id) else {
            fit.obstacle = Some(MicrophoneObstacle::Unreadable);
            microphones.push(fit);
            continue;
        };
        let eval = evaluate_capture_endpoint(endpoint, &data);
        fit.obstacle.clone_from(&eval.obstacle);
        microphones.push(fit);
        if eval.listed {
            listed.push(endpoint.id.clone());
            if eval.missing_context {
                missing_context.push(endpoint.id.clone());
            } else if eval.registered && com_ok {
                registered.push(endpoint.id.clone());
            }
        }
    }
    listed.sort();
    registered.sort();
    missing_context.sort();
    let mut selected = None;
    let mut selected_name = None;
    let mut raw_supported = None;
    let mut raw_processed = false;
    if let Some(id) = selected_id {
        let endpoint = endpoints
            .iter()
            .find(|endpoint| endpoint.id == id && endpoint.direction == DeviceDirection::Input);
        selected_name = endpoint.map(|endpoint| endpoint.friendly_name.clone());
        let verdict = match endpoint {
            None => SelectedMicrophone::None,
            Some(endpoint) => match read_capture_registry(&endpoint.id) {
                None => SelectedMicrophone::Ineligible {
                    reason: "ineligible",
                },
                Some(data) => {
                    let eval = evaluate_capture_endpoint(endpoint, &data);
                    raw_processed = effect_meets_raw(&eval, &data);
                    match eval.reason {
                        Some(reason) => SelectedMicrophone::Ineligible { reason },
                        None => SelectedMicrophone::Eligible {
                            registered: eval.registered && com_ok,
                        },
                    }
                }
            },
        };
        selected = Some(verdict);
        if endpoint.is_some() {
            raw_supported = match enumerator.device(id).map(|device| device.raw_support()) {
                Ok(RawSupport::Supported) => Some(true),
                Ok(RawSupport::Unsupported | RawSupport::Absent) => Some(false),
                Ok(RawSupport::Unreadable) | Err(_) => None,
            };
        }
    }
    super::capture_apo::CaptureProbe {
        selected,
        selected_id: selected_id.map(str::to_owned),
        selected_name,
        raw_supported,
        raw_processed,
        listed,
        registered,
        missing_context,
        microphones,
        com_ok,
        windows_11,
        arm64,
        installed,
        smart_app_control,
        restart_pending,
        console,
    }
}

/// Whether CrossFX's effect is on the microphone and may be given its RAW streams, which it then
/// processes like the ordinary ones.
fn effect_meets_raw(eval: &CaptureEndpointEval, data: &CaptureRegData) -> bool {
    eval.listed
        && data.raw_listed
        && crossfx_core::apo::mic_apo_processes(
            crossfx_core::apo::MODE_RAW_U128,
            crossfx_core::apo::MIC_APO,
        )
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct CaptureRegData {
    combined_bluetooth: bool,
    has_fx_properties: bool,
    disable_sysfx: FxValue<u32>,
    effect_pack_name: FxValue<String>,
    effect_pack_active: FxValue<bool>,
    clsid_lists: Vec<(u32, FxValue<Vec<String>>)>,
    capture_modes_well_formed: bool,
    /// [`modes_may_name_raw`] of the mode list.
    raw_listed: bool,
    format_channels: FxValue<u32>,
    context_key: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct CaptureEndpointEval {
    reason: Option<&'static str>,
    /// What `reason` stands for, in full: several share a code.
    obstacle: Option<MicrophoneObstacle>,
    listed: bool,
    context: bool,
    missing_context: bool,
    registered: bool,
}

impl CaptureEndpointEval {
    /// A device the effect has no place on.
    fn refused(reason: &'static str, obstacle: MicrophoneObstacle) -> Self {
        Self {
            reason: Some(reason),
            obstacle: Some(obstacle),
            ..Self::default()
        }
    }
}

// -------------------------------------------------------------------------------------------------
// CAPX User / Volatile property stores
// -------------------------------------------------------------------------------------------------

fn property_key(pid: u32) -> PROPERTYKEY {
    PROPERTYKEY {
        fmtid: GUID::from_u128(APO_PARAMS_FMTID_U128),
        pid,
    }
}

fn capture_property_key(pid: u32) -> PROPERTYKEY {
    PROPERTYKEY {
        fmtid: GUID::from_u128(APO_CAPTURE_FMTID_U128),
        pid,
    }
}

fn activate_store(
    enumerator: &com::Enumerator,
    endpoint_id: &str,
) -> Result<windows::Win32::Media::Audio::IAudioSystemEffectsPropertyStore, String> {
    let device = enumerator
        .device(endpoint_id)
        .map_err(|error| format!("CAPX device: {error}"))?;
    device
        .activate_system_effects_property_store(GUID::from_u128(APO_CONTEXT_GUID_U128))
        .map_err(|error| format!("CAPX activate: {error}"))
}

/// A `VT_BLOB` `PROPVARIANT` whose data is allocated with the COM allocator; its `Drop` clears it.
#[allow(unsafe_code)]
fn blob_propvariant(bytes: &[u8]) -> Result<PROPVARIANT, String> {
    let len = u32::try_from(bytes.len()).map_err(|_| "CAPX blob too large".to_owned())?;
    let mut pv = PROPVARIANT::default();
    // SAFETY: `CoTaskMemAlloc` allocates `bytes.len().max(1)` bytes; the pointer is stored in the
    // `VT_BLOB` variant, whose `Drop` (`PropVariantClear`) frees it once.
    unsafe {
        let mem = CoTaskMemAlloc(bytes.len().max(1)).cast::<u8>();
        if mem.is_null() {
            return Err("CAPX blob: out of memory".to_owned());
        }
        if !bytes.is_empty() {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), mem, bytes.len());
        }
        let inner = &mut *pv.Anonymous.Anonymous;
        inner.vt = VT_BLOB;
        inner.Anonymous.blob = windows::Win32::System::Com::BLOB {
            cbSize: len,
            pBlobData: mem,
        };
    }
    Ok(pv)
}

/// The bytes of a `VT_BLOB` `PROPVARIANT`, bounded by `max_len`.
#[allow(unsafe_code)]
fn propvariant_blob(pv: &PROPVARIANT, max_len: usize) -> Option<&[u8]> {
    // SAFETY: `pv` is a live variant owned by the caller; the union is read only when `vt` is
    // `VT_BLOB`, and the slice is bounded by `max_len` and the variant's own lifetime.
    unsafe {
        let inner = &*pv.Anonymous.Anonymous;
        if inner.vt != VT_BLOB {
            return None;
        }
        let blob = inner.Anonymous.blob;
        let len = blob.cbSize as usize;
        if blob.pBlobData.is_null() || len > max_len {
            return None;
        }
        Some(std::slice::from_raw_parts(blob.pBlobData, len))
    }
}

/// Write `bytes` as the APO control blob into the endpoint's CAPX `User` store (PID 2). Every
/// HRESULT is checked: `OpenUserPropertyStore(STGM_READWRITE)`, `SetValue`, `Commit`.
pub(crate) fn write_apo_blob_with(
    enumerator: &com::Enumerator,
    endpoint_id: &str,
    bytes: &[u8],
) -> Result<(), String> {
    if bytes.is_empty() || bytes.len() > APO_BLOB_MAX_LEN {
        return Err(format!("CAPX blob length {} out of range", bytes.len()));
    }
    let store = activate_store(enumerator, endpoint_id)?;
    // SAFETY: `store` is a live CAPX store; the returned `IPropertyStore` is owned by `user`.
    let user = unsafe { store.OpenUserPropertyStore(STGM_READWRITE.0) }
        .map_err(|error| format!("CAPX User store: {error}"))?;
    let pv = blob_propvariant(bytes)?;
    let key = property_key(APO_PARAMS_PID);
    // SAFETY: `user` and `pv` are live; `key` is a local property key.
    unsafe { user.SetValue(&raw const key, &raw const pv) }
        .map_err(|error| format!("CAPX User SetValue: {error}"))?;
    // SAFETY: `user` is live; Commit persists the value into the shared User store.
    unsafe { user.Commit() }.map_err(|error| format!("CAPX User Commit: {error}"))?;
    Ok(())
}

/// Write `bytes` as the capture APO control blob into the endpoint's CAPX `User` store
/// (capture FMTID, PID 2). Every HRESULT is checked; the bytes must be a valid capture blob
/// container (`CFXC`).
pub(crate) fn write_capture_blob_with(
    enumerator: &com::Enumerator,
    endpoint_id: &str,
    bytes: &[u8],
) -> Result<(), String> {
    if bytes.is_empty()
        || bytes.len() > APO_BLOB_MAX_LEN
        || !bytes.starts_with(&APO_CAPTURE_BLOB_MAGIC)
    {
        return Err(format!(
            "CAPX capture blob length {} out of range or wrong magic",
            bytes.len()
        ));
    }
    let store = activate_store(enumerator, endpoint_id)?;
    // SAFETY: `store` is a live CAPX store; the returned `IPropertyStore` is owned by `user`.
    let user = unsafe { store.OpenUserPropertyStore(STGM_READWRITE.0) }
        .map_err(|error| format!("CAPX User store: {error}"))?;
    let pv = blob_propvariant(bytes)?;
    let key = capture_property_key(APO_CAPTURE_PARAMS_PID);
    // SAFETY: `user` and `pv` are live; `key` is a local property key.
    unsafe { user.SetValue(&raw const key, &raw const pv) }
        .map_err(|error| format!("CAPX User SetValue: {error}"))?;
    // SAFETY: `user` is live; Commit persists the value into the shared User store.
    unsafe { user.Commit() }.map_err(|error| format!("CAPX User Commit: {error}"))?;
    Ok(())
}

fn read_volatile<T>(
    enumerator: &com::Enumerator,
    endpoint_id: &str,
    fmtid: u128,
    pid: u32,
    max_len: usize,
    decode: impl FnOnce(&[u8]) -> Option<T>,
) -> Option<T> {
    let store = activate_store(enumerator, endpoint_id).ok()?;
    // SAFETY: `store` is live; the returned property store is owned by `volatile`.
    let volatile = unsafe { store.OpenVolatilePropertyStore(STGM_READ.0) }.ok()?;
    let key = PROPERTYKEY {
        fmtid: GUID::from_u128(fmtid),
        pid,
    };
    // SAFETY: `volatile` is live; `key` is a local property key; the variant is owned here.
    let pv = unsafe { volatile.GetValue(&raw const key) }.ok()?;
    let bytes = propvariant_blob(&pv, max_len)?;
    decode(bytes)
}

/// Read and decode the heartbeat from the endpoint's CAPX `Volatile` store (PID 3).
pub(crate) fn read_apo_heartbeat_with(
    enumerator: &com::Enumerator,
    endpoint_id: &str,
) -> Option<ApoHeartbeat> {
    read_volatile(
        enumerator,
        endpoint_id,
        APO_PARAMS_FMTID_U128,
        APO_HEARTBEAT_PID,
        APO_HEARTBEAT_LEN,
        decode_apo_heartbeat,
    )
}

/// Read and decode the post-DSP meters from the endpoint's CAPX `Volatile` store (PID 4).
pub(crate) fn read_apo_meters_with(
    enumerator: &com::Enumerator,
    endpoint_id: &str,
) -> Option<ApoMeters> {
    read_volatile(
        enumerator,
        endpoint_id,
        APO_PARAMS_FMTID_U128,
        APO_METERS_PID,
        APO_METERS_LEN,
        decode_apo_meters,
    )
}

/// Read and decode the effect's word on a test sound from the endpoint's CAPX `Volatile` store
/// (PID 5).
pub(crate) fn read_apo_probe_with(
    enumerator: &com::Enumerator,
    endpoint_id: &str,
) -> Option<ApoProbeStatus> {
    read_volatile(
        enumerator,
        endpoint_id,
        APO_PARAMS_FMTID_U128,
        APO_PROBE_PID,
        APO_PROBE_LEN,
        decode_apo_probe,
    )
}

/// Read and decode the heartbeats of the capture objects from the endpoint's CAPX `Volatile`
/// store (capture FMTID, PID 3 and, of the RAW mode, 5).
pub(crate) fn read_capture_heartbeats_with(
    enumerator: &com::Enumerator,
    endpoint_id: &str,
) -> CaptureHeartbeats {
    let read = |pid| {
        read_volatile(
            enumerator,
            endpoint_id,
            APO_CAPTURE_FMTID_U128,
            pid,
            APO_CAPTURE_HEARTBEAT_LEN,
            decode_capture_heartbeat,
        )
    };
    CaptureHeartbeats {
        default: read(APO_CAPTURE_HEARTBEAT_PID),
        raw: read(APO_CAPTURE_RAW_HEARTBEAT_PID),
    }
}

/// Read and decode the live meters of the ordinary or the RAW capture object from the endpoint's
/// CAPX `Volatile` store (capture FMTID, PID 4 and 6).
pub(crate) fn read_capture_meters_with(
    enumerator: &com::Enumerator,
    endpoint_id: &str,
    raw: bool,
) -> Option<ApoCaptureMeters> {
    read_volatile(
        enumerator,
        endpoint_id,
        APO_CAPTURE_FMTID_U128,
        if raw {
            APO_CAPTURE_RAW_METERS_PID
        } else {
            APO_CAPTURE_METERS_PID
        },
        APO_CAPTURE_METERS_LEN,
        decode_capture_meters,
    )
}

// -------------------------------------------------------------------------------------------------
// Path U: non-elevated removal of our CLSID from an endpoint's composite EFX list
// -------------------------------------------------------------------------------------------------

/// An open registry key, closed on drop.
struct OwnedKey(HKEY);

/// Open `HKLM\<path>` read-only: `Ok(None)` when the key is absent, `Err(code)` on another error.
#[allow(unsafe_code)]
fn reg_open_read(path: &str) -> Result<Option<OwnedKey>, u32> {
    let path = wide(path);
    let mut open = HKEY::default();
    // SAFETY: `path` is a NUL-terminated wide string that outlives the call; `open` is a local.
    let result = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(path.as_ptr()),
            None,
            KEY_READ | KEY_WOW64_64KEY,
            &raw mut open,
        )
    };
    if result == ERROR_SUCCESS {
        Ok(Some(OwnedKey(open)))
    } else if result == ERROR_FILE_NOT_FOUND {
        Ok(None)
    } else {
        Err(result.0)
    }
}

impl Drop for OwnedKey {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: the handle was opened with `RegOpenKeyExW` and is closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// Read a registry value's raw type and bytes from an open key: `Ok(None)` when the value is
/// absent, `Err(code)` for any other error.
#[allow(unsafe_code)]
fn query_raw(key: HKEY, name: &str) -> Result<Option<(REG_VALUE_TYPE, Vec<u8>)>, u32> {
    let name = wide(name);
    let mut kind = REG_VALUE_TYPE(0);
    let mut size = 0_u32;
    // SAFETY: `key` is an open key; `name` is NUL-terminated and outlives the call; `kind` and
    // `size` are locals.
    let result = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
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
    let mut buffer = vec![0_u8; size as usize];
    let mut read = size;
    // SAFETY: `buffer` holds `read` bytes; `key` and `name` are as above.
    let result = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            Some(&raw mut kind),
            Some(buffer.as_mut_ptr()),
            Some(&raw mut read),
        )
    };
    if result != ERROR_SUCCESS {
        return Err(result.0);
    }
    buffer.truncate(read as usize);
    Ok(Some((kind, buffer)))
}

fn utf16_words(bytes: &[u8]) -> Vec<u16> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect()
}

/// Decode a `REG_SZ` or `REG_MULTI_SZ` value into its strings.
fn parse_reg_strings(kind: REG_VALUE_TYPE, bytes: &[u8]) -> Option<Vec<String>> {
    let words = utf16_words(bytes);
    let parts: Vec<String> = words
        .split(|&word| word == 0)
        .filter(|part| !part.is_empty())
        .map(String::from_utf16_lossy)
        .collect();
    if kind == REG_SZ {
        Some(parts.into_iter().take(1).collect())
    } else if kind == REG_MULTI_SZ {
        Some(parts)
    } else {
        None
    }
}

/// Encode strings as a `REG_SZ` (the first) or a `REG_MULTI_SZ`.
fn encode_reg_strings(kind: REG_VALUE_TYPE, list: &[String]) -> Option<Vec<u8>> {
    let mut words: Vec<u16> = Vec::new();
    if kind == REG_SZ {
        if let Some(first) = list.first() {
            words.extend(first.encode_utf16());
        }
        words.push(0);
    } else if kind == REG_MULTI_SZ {
        for item in list {
            words.extend(item.encode_utf16());
            words.push(0);
        }
        words.push(0);
    } else {
        return None;
    }
    Some(
        words
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<u8>>(),
    )
}

#[cfg(test)]
fn strip_clsid(list: Vec<String>) -> Vec<String> {
    strip_clsid_of(list, CLSID_RENDER_APO)
}

fn clsid_in_list_of(list: &[String], clsid: &str) -> bool {
    list.iter()
        .any(|item| item.trim().eq_ignore_ascii_case(clsid))
}

fn strip_clsid_of(list: Vec<String>, clsid: &str) -> Vec<String> {
    list.into_iter()
        .filter(|item| !item.trim().eq_ignore_ascii_case(clsid))
        .collect()
}

/// Path U (SEC-1): remove our CLSID from the endpoint's composite EFX `,15` value without
/// elevation. Only that value is touched; other values, `,7` and vendor entries stay. Reads back
/// after writing; re-reads before writing and skips if someone changed it meanwhile. `true` when
/// our CLSID is gone (or was already absent); `false` when the value could not be changed.
pub(crate) fn remove_our_clsid_from_endpoint(endpoint_id: &str) -> bool {
    remove_clsid_from_endpoint(
        endpoint_id,
        "Render",
        PKEY_COMPOSITE_FX_ENDPOINT,
        CLSID_RENDER_APO,
    )
}

/// Path U for the capture object: remove [`CLSID_CAPTURE_APO`] from the capture endpoint's
/// composite MFX `,14` value without elevation (only that value; foreign entries, the mode list
/// and every other value stay). Reads back after writing.
pub(crate) fn remove_capture_clsid_from_endpoint(endpoint_id: &str) -> bool {
    remove_clsid_from_endpoint(
        endpoint_id,
        "Capture",
        PKEY_COMPOSITE_MFX,
        CLSID_CAPTURE_APO,
    )
}

fn remove_clsid_from_endpoint(endpoint_id: &str, flow: &str, value_key: &str, clsid: &str) -> bool {
    let Some(guid) = endpoint_guid(endpoint_id) else {
        return false;
    };
    let path = format!(r"{}\{flow}\{guid}\FxProperties", com::endpoints_key());
    let path_w = wide(&path);
    let mut open = HKEY::default();
    // SAFETY: `path_w` is a NUL-terminated wide string that outlives the call; `open` a local.
    let result = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(path_w.as_ptr()),
            None,
            KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY,
            &raw mut open,
        )
    };
    if result == ERROR_FILE_NOT_FOUND {
        return true;
    }
    if result != ERROR_SUCCESS {
        log::warn!(
            "APO path U: cannot open {path} for writing (Win32 error {})",
            result.0
        );
        return false;
    }
    let key = OwnedKey(open);
    let value_name = wide(value_key);
    let query = |key: HKEY| query_raw(key, value_key);
    for _ in 0..2 {
        let (kind, bytes) = match query(key.0) {
            Ok(Some(found)) => found,
            Ok(None) => return true,
            Err(code) => {
                log::warn!(
                    "APO path U: cannot read {value_key} of {endpoint_id} (Win32 error {code})"
                );
                return false;
            }
        };
        let Some(list) = parse_reg_strings(kind, &bytes) else {
            log::warn!("APO path U: {value_key} of {endpoint_id} is not a string list");
            return false;
        };
        if !clsid_in_list_of(&list, clsid) {
            return true;
        }
        // Re-read just before writing: if another program changed the list, start over.
        match query(key.0) {
            Ok(Some((kind2, bytes2))) if kind2 == kind && bytes2 == bytes => {}
            _ => continue,
        }
        let remaining = strip_clsid_of(list, clsid);
        let write = if remaining.is_empty() {
            // SAFETY: `key.0` is open; `value_name` is NUL-terminated and outlives the call.
            let rc = unsafe { RegDeleteValueW(key.0, PCWSTR(value_name.as_ptr())) };
            rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND
        } else {
            let Some(encoded) = encode_reg_strings(kind, &remaining) else {
                return false;
            };
            // SAFETY: `key.0` is open; `value_name` is NUL-terminated; `encoded` outlives the call.
            let rc = unsafe {
                RegSetValueExW(
                    key.0,
                    PCWSTR(value_name.as_ptr()),
                    None,
                    kind,
                    Some(&encoded),
                )
            };
            rc == ERROR_SUCCESS
        };
        if !write {
            log::warn!("APO path U: could not rewrite {value_key} of {endpoint_id}");
            return false;
        }
        // Read back: our CLSID must be absent.
        let gone = match query(key.0) {
            Ok(None) => true,
            Ok(Some((kind, bytes))) => {
                parse_reg_strings(kind, &bytes).is_some_and(|list| !clsid_in_list_of(&list, clsid))
            }
            Err(_) => false,
        };
        if !gone {
            log::warn!("APO path U: read-back of {endpoint_id} still lists {clsid}");
        }
        return gone;
    }
    false
}

// -------------------------------------------------------------------------------------------------
// Guard disengage and session state
// -------------------------------------------------------------------------------------------------

/// The disengaged blob a guard writes: `engaged = false`, generation 1, a live lease stamp, and
/// the minimal v1.0 minor (an empty snapshot needs no reverb extension).
pub(crate) fn disengage_blob(now_ft: u64) -> ApoControlBlob {
    ApoControlBlob {
        engaged: false,
        generation: 1,
        renewed_at: now_ft,
        lease_ms: APO_LEASE_MS,
        minor: crossfx_core::apo::APO_BLOB_MINOR_V1_0,
        ..ApoControlBlob::default()
    }
}

/// Write a disengaged blob to every active render endpoint that lists our CLSID or has our
/// context key (the crash guard's APO duty; rev 4 R4-D40). Returns `true` when every write made
/// succeeded (and when there was nothing to write), `false` if any failed.
pub fn disengage_apo_all_registered() -> bool {
    let run = || -> bool {
        let Ok(_apartment) = com::Apartment::join() else {
            return false;
        };
        let Ok(enumerator) = com::Enumerator::new() else {
            return false;
        };
        let Ok(endpoints) = enumerator.endpoints(DeviceDirection::Output) else {
            return false;
        };
        let bytes = encode_apo_blob(&disengage_blob(now_filetime()));
        let mut ok = true;
        for endpoint in endpoints {
            if !(endpoint_lists_clsid(&endpoint.id) || endpoint_has_context(&endpoint.id)) {
                continue;
            }
            if let Err(error) = write_apo_blob_with(&enumerator, &endpoint.id, &bytes) {
                log::warn!("APO guard: could not disengage {}: {error}", endpoint.id);
                ok = false;
            }
        }
        ok
    };
    std::thread::Builder::new()
        .name("crossfx-apo-disengage".to_owned())
        .spawn(run)
        .ok()
        .and_then(|thread| thread.join().ok())
        .unwrap_or(false)
}

/// Whether a capture endpoint's composite MFX `,14` value names [`CLSID_CAPTURE_APO`] (the
/// guard's scan and path U).
fn capture_endpoint_lists_clsid(endpoint_id: &str) -> bool {
    let Some(guid) = endpoint_guid(endpoint_id) else {
        return false;
    };
    let fx_path = format!(r"{CAPTURE_ROOT}\{guid}\FxProperties");
    let Ok(Some(key)) = reg_open_read(&fx_path) else {
        return false;
    };
    match read_list_value(query_raw(key.0, PKEY_COMPOSITE_MFX)) {
        FxValue::Present(list) => list
            .iter()
            .any(|entry| entry.trim().eq_ignore_ascii_case(CLSID_CAPTURE_APO)),
        _ => false,
    }
}

/// Whether a capture endpoint has the CAPX context key.
fn capture_endpoint_has_context(endpoint_id: &str) -> bool {
    let Some(guid) = endpoint_guid(endpoint_id) else {
        return false;
    };
    let path = format!(r"{CAPTURE_ROOT}\{guid}\FxProperties\{APO_CONTEXT_GUID}");
    matches!(reg_open_read(&path), Ok(Some(_)))
}

/// The crash guard's capture APO duty (plan 3.1): write a disengaged capture blob to every
/// active capture endpoint that lists CrossFX's capture CLSID or has its context key, through
/// the CAPX `User` store (capture FMTID, PID 2). Returns `true` when every write succeeded (and
/// when there was nothing to write).
pub fn disengage_capture_all_registered() -> bool {
    let run = || -> bool {
        let Ok(_apartment) = com::Apartment::join() else {
            return false;
        };
        let Ok(enumerator) = com::Enumerator::new() else {
            return false;
        };
        let Ok(endpoints) = enumerator.endpoints(DeviceDirection::Input) else {
            return false;
        };
        let blob = super::capture_apo::disengage_capture_blob(now_filetime());
        let bytes = encode_capture_blob(&blob);
        let mut ok = true;
        for endpoint in endpoints {
            if !(capture_endpoint_lists_clsid(&endpoint.id)
                || capture_endpoint_has_context(&endpoint.id))
            {
                continue;
            }
            if let Err(error) = write_capture_blob_with(&enumerator, &endpoint.id, &bytes) {
                log::warn!(
                    "APO guard: could not disengage the capture effect on {}: {error}",
                    endpoint.id
                );
                ok = false;
            }
        }
        ok
    };
    std::thread::Builder::new()
        .name("crossfx-capture-apo-disengage".to_owned())
        .spawn(run)
        .ok()
        .and_then(|thread| thread.join().ok())
        .unwrap_or(false)
}

/// Whether a heartbeat is fresh at `now_ft` (rev 4 R4-D39): a non-zero pid, `written_at` non-zero,
/// not in the future (any future stamp is stale) and at most
/// [`APO_HEARTBEAT_FRESH_SECS`] old.
pub(crate) fn heartbeat_fresh(heartbeat: &ApoHeartbeat, now_ft: u64) -> bool {
    if heartbeat.pid == 0 || heartbeat.written_at == 0 {
        return false;
    }
    let Some(age) = now_ft.checked_sub(heartbeat.written_at) else {
        return false;
    };
    age <= APO_HEARTBEAT_FRESH_TICKS
}

/// Whether a heartbeat proves the effect is processing: fresh, DEFAULT mode, `Processing`.
pub(crate) fn heartbeat_processing(heartbeat: &ApoHeartbeat, now_ft: u64) -> bool {
    heartbeat_fresh(heartbeat, now_ft)
        && heartbeat.mode == 0
        && heartbeat.state == ApoAckState::Processing
}

/// Whether a heartbeat reports a terminal loaded state rather than a missing effect: the lock
/// was accepted outside the processing scope (`unsupported_format`), allocation inside audiodg
/// failed and the lock is pass-through (`out_of_memory`), or the obsolete FxSound-endpoint
/// classification passed the object through. The effect is loaded and deliberately not
/// processing, so these are never negative load evidence (rev 4 R4-D39; SEC-1).
pub(crate) fn heartbeat_terminal(heartbeat: &ApoHeartbeat) -> bool {
    heartbeat.state.is_terminal()
}

/// Whether a heartbeat proves the effect left processing after the disengage blob of
/// `generation`: fresh, `applied_generation >= generation`, and its state is not `Processing`.
pub(crate) fn heartbeat_acknowledges_disengage(
    heartbeat: &ApoHeartbeat,
    now_ft: u64,
    generation: u32,
) -> bool {
    heartbeat_fresh(heartbeat, now_ft)
        && heartbeat.applied_generation >= generation
        && heartbeat.state != ApoAckState::Processing
}

/// The blob writer's pure session state (rev 4 R4-D37/D40): generation, event counters, the last
/// written blob and the lease renewal cadence.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ApoSession {
    /// Generation of the last blob written; 0 before the first write; every write bumps it.
    pub(crate) generation: u32,
    /// Whether the last blob written was engaged.
    pub(crate) engaged: bool,
    /// The endpoint the last engaged blob went to.
    pub(crate) active_endpoint: Option<String>,
    /// The parameters last written.
    pub(crate) last_params: DspParams,
    /// What the effect is to play besides the presets, carried in every engaged blob.
    pub(crate) stages: ApoStages,
    /// The last blob written.
    pub(crate) last_blob: Option<ApoControlBlob>,
    /// When the last blob was written.
    pub(crate) last_push: Option<Instant>,
    /// Filter-state reset counter carried in every blob.
    pub(crate) reset_filter_seq: u64,
    /// Monotonic event counters (see `APO_EVENT_*`).
    pub(crate) events: [u32; APO_EVENT_SLOTS],
    /// The last write error, so it is logged once.
    pub(crate) last_write_error: Option<String>,
}

impl Default for ApoSession {
    fn default() -> Self {
        Self {
            generation: 0,
            engaged: false,
            active_endpoint: None,
            last_params: DspParams::default(),
            stages: ApoStages::default(),
            last_blob: None,
            last_push: None,
            reset_filter_seq: 0,
            events: [0; APO_EVENT_SLOTS],
            last_write_error: None,
        }
    }
}

impl ApoSession {
    fn bump(&mut self, slot: usize) {
        if let Some(counter) = self.events.get_mut(slot) {
            *counter = counter.wrapping_add(1);
            if *counter == 0 {
                *counter = 1;
            }
        }
    }

    fn bump_reset_filter(&mut self) {
        self.reset_filter_seq = self.reset_filter_seq.wrapping_add(1);
        if self.reset_filter_seq == 0 {
            self.reset_filter_seq = 1;
        }
    }

    /// Account for one drained DSP event in the blob's counters (rev 4 R4-D37): reset filter
    /// state, spectrum, processed time, reverb tail ended/moved; `ResetAfterWake` resets the
    /// filter state and ends the tail. A test sound is no event here: it goes with the stages
    /// (`super::apo_stages`); the capture statistics are the input lane's.
    pub(crate) fn note_event(&mut self, event: DspEvent) {
        match event {
            DspEvent::ResetFilterState => {
                self.bump_reset_filter();
                self.bump(APO_EVENT_RESET_FILTER_STATE);
            }
            DspEvent::ResetAfterWake => {
                self.bump_reset_filter();
                self.bump(APO_EVENT_RESET_FILTER_STATE);
                self.bump(APO_EVENT_REVERB_TAIL_STOPPED);
            }
            DspEvent::ResetSpectrum => self.bump(APO_EVENT_RESET_SPECTRUM),
            DspEvent::ResetProcessedTime => self.bump(APO_EVENT_RESET_PROCESSED_TIME),
            DspEvent::ReverbTail(TailEnd::Stopped) => self.bump(APO_EVENT_REVERB_TAIL_STOPPED),
            DspEvent::ReverbTail(TailEnd::Moved) => self.bump(APO_EVENT_REVERB_TAIL_MOVED),
            DspEvent::ResetCaptureStats | DspEvent::Probe(_) | DspEvent::StopProbe => {}
        }
    }

    /// The next blob to write (generation bumped, lease stamped, params sanitised).
    pub(crate) fn next_blob(
        &self,
        engaged: bool,
        mut params: DspParams,
        now_ft: u64,
    ) -> ApoControlBlob {
        params.sanitise();
        let next = self.generation.wrapping_add(1);
        let mut blob = ApoControlBlob {
            engaged,
            generation: if next == 0 { 1 } else { next },
            renewed_at: now_ft,
            lease_ms: APO_LEASE_MS,
            reset_filter_seq: self.reset_filter_seq,
            events: self.events,
            params,
            stages: if engaged {
                self.stages
            } else {
                ApoStages::default()
            },
            minor: 0,
            budget_frames: 0,
        };
        blob.minor = blob.required_minor();
        blob
    }

    /// Whether another engaged blob must be written now for `target`: a transition, an event, a
    /// changed parameter or stage (at most every [`APO_WRITE_MIN`]; a test sound asked for or
    /// stopped at once) or the 2 s lease renewal. A disengaged session writes nothing periodically.
    pub(crate) fn write_due(
        &self,
        target: &str,
        desired_engaged: bool,
        params: &DspParams,
        now: Instant,
    ) -> bool {
        if self.engaged != desired_engaged {
            return true;
        }
        if !desired_engaged {
            return false;
        }
        if self.active_endpoint.as_deref() != Some(target) {
            return true;
        }
        let Some(last) = self.last_blob else {
            return true;
        };
        if last.reset_filter_seq != self.reset_filter_seq || last.events != self.events {
            return true;
        }
        if last.stages.probe.map(|arm| arm.id) != self.stages.probe.map(|arm| arm.id) {
            return true;
        }
        let mut current = *params;
        current.sanitise();
        if last.params != current || last.stages != self.stages {
            return self
                .last_push
                .is_none_or(|at| now.saturating_duration_since(at) >= APO_WRITE_MIN);
        }
        self.last_push.is_none_or(|at| {
            now.saturating_duration_since(at) >= Duration::from_millis(APO_RENEW_MS)
        })
    }

    /// Record a blob that was written successfully.
    pub(crate) fn record_write(
        &mut self,
        endpoint: Option<String>,
        blob: ApoControlBlob,
        now: Instant,
    ) {
        self.generation = blob.generation;
        self.engaged = blob.engaged;
        self.active_endpoint = if blob.engaged { endpoint } else { None };
        self.last_params = blob.params;
        self.last_blob = Some(blob);
        self.last_push = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wasapi::endpoints::tests::{OUT, endpoint, fxsound, speakers};
    use crossfx_core::apo::{
        APO_HEARTBEAT_MAGIC, APO_HEARTBEAT_SCHEMA, encode_apo_blob, encode_apo_heartbeat,
    };
    use windows::Win32::System::Registry::REG_DWORD;

    fn heartbeat(state: ApoAckState, generation: u32, written_at: u64) -> ApoHeartbeat {
        ApoHeartbeat {
            pid: 1234,
            lock_serial: 1,
            mode: 0,
            applied_generation: generation,
            applied_major: 1,
            applied_minor: 0,
            known_minor: 0,
            channel_mask: 0,
            state,
            sample_rate: 48_000,
            channels: 2,
            frames_total: 1000,
            processed_frames: 900,
            written_at,
            budget_left_frames: 100,
        }
    }

    #[test]
    fn heartbeat_freshness_requires_a_real_recent_non_future_stamp() {
        let base = 134_000_000_000_000_000_u64;
        let hb = heartbeat(ApoAckState::Processing, 3, base);
        assert!(heartbeat_fresh(&hb, base));
        assert!(heartbeat_fresh(&hb, base + APO_HEARTBEAT_FRESH_TICKS));
        assert!(!heartbeat_fresh(&hb, base + APO_HEARTBEAT_FRESH_TICKS + 1));
        assert!(!heartbeat_fresh(&hb, base - 1), "future stamp is stale");
        assert!(!heartbeat_fresh(&ApoHeartbeat { pid: 0, ..hb }, base));
        assert!(!heartbeat_fresh(
            &ApoHeartbeat {
                written_at: 0,
                ..hb
            },
            base
        ));
        assert!(heartbeat_processing(&hb, base));
        assert!(!heartbeat_processing(&ApoHeartbeat { mode: 1, ..hb }, base));
        assert!(!heartbeat_processing(
            &ApoHeartbeat {
                state: ApoAckState::PassThrough,
                ..hb
            },
            base
        ));
        assert!(!heartbeat_processing(&hb, base + 6 * 10_000_000));
    }

    #[test]
    fn disengage_ack_needs_fresh_generation_and_not_processing() {
        let base = 134_000_000_000_000_000_u64;
        let mut hb = heartbeat(ApoAckState::PassThrough, 5, base);
        assert!(heartbeat_acknowledges_disengage(&hb, base, 5));
        assert!(!heartbeat_acknowledges_disengage(&hb, base, 6));
        hb.state = ApoAckState::Processing;
        assert!(!heartbeat_acknowledges_disengage(&hb, base, 5));
        hb.state = ApoAckState::Disengaged;
        assert!(heartbeat_acknowledges_disengage(&hb, base, 4));
        assert!(!heartbeat_acknowledges_disengage(
            &hb,
            base + APO_HEARTBEAT_FRESH_TICKS + 1,
            4
        ));
    }

    #[test]
    fn heartbeat_wire_constants_are_the_80_byte_v1_0() {
        let hb = heartbeat(ApoAckState::UnsupportedFormat, 7, 1);
        let encoded = encode_apo_heartbeat(&hb);
        assert_eq!(encoded.len(), 80);
        assert_eq!(encoded.len(), APO_HEARTBEAT_LEN);
        assert_eq!(&encoded[0..4], &APO_HEARTBEAT_MAGIC);
        assert_eq!(
            u32::from_le_bytes(encoded[4..8].try_into().unwrap()),
            APO_HEARTBEAT_SCHEMA
        );
        assert_eq!(decode_apo_heartbeat(&encoded), Some(hb));
    }

    #[test]
    fn session_maps_dsp_events_to_the_frozen_slots() {
        let mut session = ApoSession::default();
        session.note_event(DspEvent::ResetFilterState);
        session.note_event(DspEvent::ResetSpectrum);
        session.note_event(DspEvent::ResetProcessedTime);
        session.note_event(DspEvent::ReverbTail(TailEnd::Stopped));
        session.note_event(DspEvent::ReverbTail(TailEnd::Moved));
        session.note_event(DspEvent::ResetAfterWake);
        session.note_event(DspEvent::ResetCaptureStats);
        session.note_event(DspEvent::StopProbe);
        assert_eq!(session.events[APO_EVENT_RESET_FILTER_STATE], 2);
        assert_eq!(session.events[APO_EVENT_RESET_SPECTRUM], 1);
        assert_eq!(session.events[APO_EVENT_RESET_PROCESSED_TIME], 1);
        assert_eq!(session.events[APO_EVENT_REVERB_TAIL_STOPPED], 2);
        assert_eq!(session.events[APO_EVENT_REVERB_TAIL_MOVED], 1);
        assert_eq!(session.reset_filter_seq, 2);
    }

    #[test]
    fn session_writes_on_transition_change_and_lease_renewal_only() {
        let mut session = ApoSession::default();
        let params = DspParams::default();
        let t0 = Instant::now();
        let ft0 = 134_000_000_000_000_000_u64;
        let target = "{0.0.0.00000000}.{11111111-1111-1111-1111-111111111111}";

        // First engage is due, generation starts at 1.
        assert!(session.write_due(target, true, &params, t0));
        let blob = session.next_blob(true, params, ft0);
        assert_eq!(blob.generation, 1);
        assert_eq!(blob.lease_ms, APO_LEASE_MS);
        assert_eq!(blob.renewed_at, ft0);
        session.record_write(Some(target.to_owned()), blob, t0);

        // Unchanged params: no write until the 2 s renewal.
        let t1 = t0 + Duration::from_millis(APO_RENEW_MS - 1);
        assert!(!session.write_due(target, true, &params, t1));
        let t2 = t0 + Duration::from_millis(APO_RENEW_MS);
        assert!(session.write_due(target, true, &params, t2));
        let renewed = session.next_blob(true, params, ft0 + APO_RENEW_MS * 10_000);
        assert_eq!(renewed.generation, 2);
        session.record_write(Some(target.to_owned()), renewed, t2);

        // A new event writes at once, even inside the lease period.
        session.note_event(DspEvent::ResetSpectrum);
        let t3 = t2 + Duration::from_millis(1);
        assert!(session.write_due(target, true, &params, t3));
        let evented = session.next_blob(true, params, ft0 + 2_000_010_000);
        assert_eq!(evented.events[APO_EVENT_RESET_SPECTRUM], 1);
        assert_eq!(evented.generation, 3);
        session.record_write(Some(target.to_owned()), evented, t3);

        // A parameter change is throttled to APO_WRITE_MIN.
        let mut louder = params;
        louder.master_gain_db = 3.0;
        assert!(!session.write_due(target, true, &louder, t3));
        let t4 = t3 + APO_WRITE_MIN;
        assert!(session.write_due(target, true, &louder, t4));
        let changed = session.next_blob(true, louder, ft0 + 3_000_000_000);
        assert_eq!(changed.generation, 4);
        session.record_write(Some(target.to_owned()), changed, t4);

        // A target switch is due; a disengaged session never renews.
        let other = "{0.0.0.00000000}.{22222222-2222-2222-2222-222222222222}";
        assert!(session.write_due(other, true, &louder, t4));
        assert!(session.write_due(target, false, &louder, t4));
        let off = session.next_blob(false, louder, ft0 + 4_000_000_000);
        session.record_write(None, off, t4);
        assert!(!session.write_due(target, false, &louder, t4 + Duration::from_secs(60)));
    }

    #[test]
    fn disengaging_resets_the_engaged_state_and_keeps_generation_monotonic() {
        let mut session = ApoSession::default();
        let t0 = Instant::now();
        let ft = 134_000_000_000_000_000_u64;
        let ep = "{0.0.0.00000000}.{11111111-1111-1111-1111-111111111111}";
        let params = DspParams::default();
        let on = session.next_blob(true, params, ft);
        session.record_write(Some(ep.to_owned()), on, t0);
        assert!(session.engaged);
        assert_eq!(session.active_endpoint.as_deref(), Some(ep));
        let off = session.next_blob(false, params, ft + 10_000);
        assert_eq!(off.generation, 2);
        assert!(!off.engaged);
        assert!(!off.lease_active(ft + 10_000 + 10_001 * 10_000));
        session.record_write(None, off, t0 + Duration::from_secs(1));
        assert!(!session.engaged);
        assert_eq!(session.active_endpoint, None);
        assert_eq!(session.generation, 2);
    }

    #[test]
    fn written_blobs_carry_the_minimal_minor_for_their_fields() {
        let session = ApoSession::default();
        let ft = 134_000_000_000_000_000_u64;
        let configured = |algorithm| {
            let config = crossfx_core::ReverbConfig::for_algorithm(algorithm);
            DspParams {
                mode_reverb: config.to_mode_reverb(50),
                ..DspParams::default()
            }
        };
        let hall = session.next_blob(
            true,
            DspParams {
                mode_reverb: crossfx_core::messages::ModeReverb::Hall { strength: 50 },
                ..DspParams::default()
            },
            ft,
        );
        assert_eq!(hall.minor, crossfx_core::apo::APO_BLOB_MINOR_V1_0);
        let bytes = encode_apo_blob(&hall);
        assert_eq!(bytes.len(), 372);
        assert_eq!(u16::from_le_bytes([bytes[6], bytes[7]]), 0);
        let off = session.next_blob(false, DspParams::default(), ft);
        assert_eq!(off.minor, crossfx_core::apo::APO_BLOB_MINOR_V1_0);
        assert_eq!(encode_apo_blob(&off).len(), 372);
        let custom = session.next_blob(
            true,
            configured(crossfx_core::ReverbAlgorithm::Cathedral),
            ft,
        );
        assert_eq!(custom.minor, crossfx_core::apo::APO_BLOB_MINOR_V1_1);
        let bytes = encode_apo_blob(&custom);
        assert_eq!(bytes.len(), 404);
        assert_eq!(u16::from_le_bytes([bytes[6], bytes[7]]), 1);
    }

    #[test]
    fn build_numbers_and_braced_guids_parse_as_the_probe_needs() {
        assert_eq!(
            parse_build_number(&RegValue::Sz(" 26300 ".to_owned())),
            Some(26_300)
        );
        assert_eq!(parse_build_number(&RegValue::Dword(22_000)), Some(22_000));
        assert_eq!(parse_build_number(&RegValue::Sz("abc".to_owned())), None);
        assert_eq!(parse_build_number(&RegValue::Qword(1)), None);
        assert!(is_braced_guid(CLSID_RENDER_APO));
        assert!(is_braced_guid(&CLSID_RENDER_APO.to_lowercase()));
        assert!(!is_braced_guid("{62dc1a93-ae24-464c-a43e-452f824c425}"));
        assert!(!is_braced_guid("{..\\..\\somewhere-else------------}"));
        assert!(!is_braced_guid("62dc1a93-ae24-464c-a43e-452f824c42500"));
    }

    #[test]
    fn registry_string_lists_round_trip_and_strip_only_our_clsid() {
        let vendor = "{62dc1a93-ae24-464c-a43e-452f824c4250}".to_owned();
        let list = vec![CLSID_RENDER_APO.to_owned(), vendor.clone()];
        let bytes = encode_reg_strings(REG_MULTI_SZ, &list).expect("multisz");
        assert_eq!(parse_reg_strings(REG_MULTI_SZ, &bytes), Some(list.clone()));
        let remaining = strip_clsid(list);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0], vendor);
        let encoded = encode_reg_strings(REG_MULTI_SZ, &remaining).expect("multisz");
        assert_eq!(
            parse_reg_strings(REG_MULTI_SZ, &encoded),
            Some(remaining.clone())
        );
        let only_ours = strip_clsid(vec![CLSID_RENDER_APO.to_owned()]);
        assert!(only_ours.is_empty());
        let sz = encode_reg_strings(REG_SZ, std::slice::from_ref(&vendor)).expect("sz");
        assert_eq!(parse_reg_strings(REG_SZ, &sz), Some(vec![vendor]));
        assert_eq!(parse_reg_strings(REG_DWORD, &[1, 0, 0, 0]), None);
    }

    #[test]
    fn disengage_blob_is_a_valid_unengaged_v1_blob() {
        let ft = 134_000_000_000_000_000_u64;
        let blob = disengage_blob(ft);
        let bytes = encode_apo_blob(&blob);
        assert_eq!(bytes.len(), 372, "the guard's disengaged blob is v1.0");
        assert_eq!(u16::from_le_bytes([bytes[6], bytes[7]]), 0);
        let decoded = crossfx_core::apo::decode_apo_blob(&bytes).expect("decodes");
        assert!(!decoded.engaged);
        assert_eq!(decoded.generation, 1);
        assert_eq!(decoded.renewed_at, ft);
        assert_eq!(decoded.lease_ms, APO_LEASE_MS);
        assert!(!decoded.effective_engaged(ft));
    }

    #[test]
    fn only_hardware_render_endpoints_that_are_not_virtual_or_fxsound_are_eligible() {
        assert!(is_eligible_endpoint(&speakers()));
        assert!(!is_eligible_endpoint(&fxsound()));
        let mut input = speakers();
        input.direction = DeviceDirection::Input;
        assert!(!is_eligible_endpoint(&input));
        let mut virtual_cable_on_usb = endpoint(
            "{0.0.0.00000000}.{deadbeef}",
            OUT,
            "CABLE Input (VB-Audio Virtual Cable)",
            "CABLE Input",
            "VB-Audio Virtual Cable",
        );
        virtual_cable_on_usb.enumerator = "USB".to_owned();
        assert!(
            is_eligible_endpoint(&virtual_cable_on_usb),
            "on a hardware bus the names are the device's say-so; virtual_kind is None"
        );
        let mut no_bus = speakers();
        no_bus.enumerator.clear();
        assert!(!is_eligible_endpoint(&no_bus), "unknown bus fails closed");
        let mut root = speakers();
        root.enumerator = "ROOT".to_owned();
        assert!(!is_eligible_endpoint(&root));
        let mut bluetooth_le = speakers();
        bluetooth_le.enumerator = "BLUETOOTHLEDEVICE".to_owned();
        assert!(!is_eligible_endpoint(&bluetooth_le));
        // A hardware-bus endpoint whose parent devnode is classified as FxSound's driver.
        let mut fxsound_parent = speakers();
        fxsound_parent.parent = Some(crate::wasapi::endpoints::Parent {
            instance_id: r"USB\VID_0000&PID_0000\1".to_owned(),
            service: Some("FXVAD".to_owned()),
            hardware_ids: Vec::new(),
            compatible_ids: Vec::new(),
            working: true,
        });
        assert!(!is_eligible_endpoint(&fxsound_parent));
    }

    fn capture_reg_data() -> CaptureRegData {
        CaptureRegData {
            combined_bluetooth: false,
            has_fx_properties: true,
            disable_sysfx: FxValue::Absent,
            effect_pack_name: FxValue::Absent,
            effect_pack_active: FxValue::Absent,
            clsid_lists: vec![(14, FxValue::Present(vec![CLSID_CAPTURE_APO.to_owned()]))],
            capture_modes_well_formed: true,
            raw_listed: false,
            format_channels: FxValue::Present(1),
            context_key: true,
        }
    }

    #[test]
    fn the_effect_meets_raw_where_the_mode_list_names_it_or_says_nothing() {
        use crossfx_core::apo::{MODE_COMMUNICATIONS, MODE_DEFAULT, MODE_RAW};
        let list = |modes: &[&str]| {
            FxValue::Present(modes.iter().map(|mode| (*mode).to_owned()).collect())
        };
        assert!(!modes_may_name_raw(&list(&[MODE_DEFAULT])));
        assert!(!modes_may_name_raw(&list(&[
            MODE_DEFAULT,
            MODE_COMMUNICATIONS
        ])));
        assert!(modes_may_name_raw(&list(&[MODE_DEFAULT, MODE_RAW])));
        assert!(modes_may_name_raw(&list(&[
            &MODE_RAW.to_ascii_lowercase(),
            MODE_DEFAULT
        ])));
        assert!(modes_may_name_raw(&list(&[])));
        assert!(modes_may_name_raw(&FxValue::Absent));
        // Such a list makes the microphone ineligible: no effect runs on it.
        assert!(!modes_may_name_raw(&FxValue::Malformed));

        // Without the effect on the microphone nothing of CrossFX's processes its RAW streams.
        let mut data = capture_reg_data();
        data.raw_listed = true;
        let on = CaptureEndpointEval {
            listed: true,
            ..CaptureEndpointEval::default()
        };
        assert!(effect_meets_raw(&on, &data));
        assert!(!effect_meets_raw(&CaptureEndpointEval::default(), &data));
        data.raw_listed = false;
        assert!(!effect_meets_raw(&on, &data));
    }

    #[test]
    fn every_refused_microphone_has_the_obstacle_that_refuses_it() {
        use MicrophoneObstacle as Obstacle;
        type Change<'a> = &'a dyn Fn(&mut CaptureRegData);
        let microphone = |bus: &str| {
            let mut ep = endpoint(
                "{0.0.1.00000000}.{c1c1c1c1-1111-4222-8333-444444444444}",
                DeviceDirection::Input,
                "Microphone (USB Audio)",
                "Microphone",
                "USB Audio",
            );
            ep.enumerator = bus.to_owned();
            ep
        };
        let of = |ep: &Endpoint, change: &dyn Fn(&mut CaptureRegData)| {
            let mut data = capture_reg_data();
            change(&mut data);
            let eval = evaluate_capture_endpoint(ep, &data);
            assert_eq!(
                eval.reason.is_some(),
                eval.obstacle.is_some(),
                "a refusal has both: {eval:?}"
            );
            eval.obstacle
        };
        for bus in HARDWARE_ENUMERATORS {
            assert_eq!(of(&microphone(bus), &|_| {}), None, "{bus}");
        }
        for (bus, expected) in [
            ("ROOT", Obstacle::Virtual),
            // Real microphones: never called virtual, and never said to be of no use.
            ("SOUNDWIRE", Obstacle::Bus("SOUNDWIRE".to_owned())),
            ("ACP", Obstacle::Bus("ACP".to_owned())),
            ("", Obstacle::Bus(String::new())),
        ] {
            assert_eq!(of(&microphone(bus), &|_| {}), Some(expected), "{bus}");
        }
        let mut broken = microphone("USB");
        broken.parent = Some(crate::wasapi::endpoints::Parent::default());
        assert_eq!(of(&broken, &|_| {}), Some(Obstacle::DriverNotWorking));
        let maker = |data: &mut CaptureRegData| {
            data.clsid_lists = vec![(
                13,
                FxValue::Present(vec!["{55555555-5555-4555-8555-555555555555}".to_owned()]),
            )];
        };
        let changes: [(Change<'_>, Obstacle); 9] = [
            (
                &|d| d.combined_bluetooth = true,
                Obstacle::CombinedBluetooth,
            ),
            (&|d| d.has_fx_properties = false, Obstacle::NoEffectSettings),
            (&maker, Obstacle::VendorEffects),
            (
                &|d| d.clsid_lists = vec![(14, FxValue::Malformed)],
                Obstacle::Unreadable,
            ),
            (
                &|d| d.disable_sysfx = FxValue::Present(1),
                Obstacle::EnhancementsOff,
            ),
            (
                &|d| d.disable_sysfx = FxValue::Malformed,
                Obstacle::Unreadable,
            ),
            (
                &|d| d.effect_pack_active = FxValue::Present(true),
                Obstacle::EffectPack,
            ),
            (
                &|d| d.format_channels = FxValue::Present(9),
                Obstacle::DeviceFormat,
            ),
            (
                &|d| d.capture_modes_well_formed = false,
                Obstacle::Unreadable,
            ),
        ];
        for (change, expected) in changes {
            assert_eq!(of(&microphone("USB"), change), Some(expected));
        }
    }

    #[test]
    fn capture_engine_eligibility_pack_and_lists_fail_closed_like_the_helper() {
        let ep = endpoint(
            "{0.0.1.00000000}.{c1c1c1c1-1111-4222-8333-444444444444}",
            DeviceDirection::Input,
            "Микрофон (USB Audio)",
            "Микрофон",
            "USB Audio",
        );
        let eval = evaluate_capture_endpoint(&ep, &capture_reg_data());
        assert_eq!(eval.reason, None);
        assert!(eval.listed && eval.context && eval.registered && !eval.missing_context);
        let mut data = capture_reg_data();
        data.context_key = false;
        let eval = evaluate_capture_endpoint(&ep, &data);
        assert_eq!(eval.reason, None);
        assert!(eval.missing_context && !eval.registered);
        // Real Windows 11 Voice Clarity association value passes; a vendor pack called "Voice
        // Clarity", Enabled=1 without a name, or a malformed pack fails closed.
        for (name, active, ok) in [
            (
                FxValue::Present(
                    r"SWD\DRIVERENUM\{96bedf2c-18cb-4a15-b821-5e95ed0fea61}#VocaEffectPack&1&879E6FE&0"
                        .to_owned(),
                ),
                FxValue::Present(true),
                true,
            ),
            (
                FxValue::Present("Windows Voice Clarity pack".to_owned()),
                FxValue::Present(true),
                false,
            ),
            (FxValue::Absent, FxValue::Present(true), false),
            (
                FxValue::Present("Voice Clarity".to_owned()),
                FxValue::Present(true),
                false,
            ),
            (FxValue::Malformed, FxValue::Absent, false),
        ] {
            let mut data = capture_reg_data();
            data.effect_pack_name = name;
            data.effect_pack_active = active;
            let eval = evaluate_capture_endpoint(&ep, &data);
            assert_eq!(
                eval.reason.is_none(),
                ok,
                "{:?} {:?}",
                data.effect_pack_name,
                data.effect_pack_active
            );
            if !ok {
                assert_eq!(eval.reason, Some("effect_pack"));
            }
        }
        // Vendor list in a non-composite list or duplicate own CLSID in ,14 fails closed.
        for (pid, list) in [
            (5, vec![CLSID_CAPTURE_APO.to_owned()]),
            (
                14,
                vec![CLSID_CAPTURE_APO.to_owned(), CLSID_CAPTURE_APO.to_owned()],
            ),
            (
                14,
                vec!["{55555555-5555-4555-8555-555555555555}".to_owned()],
            ),
            // Ours is the one closest to the device, or it is not the helper's doing.
            (
                14,
                vec![
                    "{55555555-5555-4555-8555-555555555555}".to_owned(),
                    CLSID_CAPTURE_APO.to_owned(),
                ],
            ),
        ] {
            let mut data = capture_reg_data();
            data.clsid_lists = vec![(pid, FxValue::Present(list))];
            let eval = evaluate_capture_endpoint(&ep, &data);
            assert_eq!(eval.reason, Some("vendor_effects"), "pid {pid}");
            assert!(!eval.registered);
        }
        // Set up with the maker's effects on the user's word: beside them, or instead of the one
        // in the mode place while those in the others go on.
        let maker = || "{55555555-5555-4555-8555-555555555555}".to_owned();
        let own = || CLSID_CAPTURE_APO.to_owned();
        for (lists, ok) in [
            (vec![(14, vec![own(), maker()])], true),
            (
                vec![
                    (5, vec![maker()]),
                    (13, vec![maker()]),
                    (14, vec![own(), maker()]),
                    (15, vec![maker()]),
                ],
                true,
            ),
            (vec![(13, vec![maker()]), (14, vec![own()])], true),
            (vec![(13, vec![own()]), (14, vec![own(), maker()])], false),
            (vec![(14, vec![own(), maker(), own()])], false),
            (vec![(13, vec![maker()])], false),
        ] {
            let mut data = capture_reg_data();
            data.clsid_lists = lists
                .iter()
                .map(|(pid, list)| (*pid, FxValue::Present(list.clone())))
                .collect();
            let eval = evaluate_capture_endpoint(&ep, &data);
            assert_eq!(eval.reason.is_none(), ok, "{lists:?}");
            assert_eq!(eval.registered, ok, "{lists:?}");
        }
        let mut data = capture_reg_data();
        data.clsid_lists.push((13, FxValue::Malformed));
        assert_eq!(
            evaluate_capture_endpoint(&ep, &data).reason,
            Some("vendor_effects")
        );
        // Format, enhancements, combined Bluetooth, missing FxProperties, broken devnode.
        let mut data = capture_reg_data();
        for channels in [1, 4, 8] {
            data.format_channels = FxValue::Present(channels);
            assert_eq!(evaluate_capture_endpoint(&ep, &data).reason, None);
        }
        data.format_channels = FxValue::Present(9);
        assert_eq!(
            evaluate_capture_endpoint(&ep, &data).reason,
            Some("device_format")
        );
        data.format_channels = FxValue::Malformed;
        assert_eq!(
            evaluate_capture_endpoint(&ep, &data).reason,
            Some("device_format")
        );
        let mut data = capture_reg_data();
        data.disable_sysfx = FxValue::Present(1);
        assert_eq!(
            evaluate_capture_endpoint(&ep, &data).reason,
            Some("enhancements_off")
        );
        let mut data = capture_reg_data();
        data.combined_bluetooth = true;
        assert_eq!(
            evaluate_capture_endpoint(&ep, &data).reason,
            Some("ineligible")
        );
        let mut data = capture_reg_data();
        data.has_fx_properties = false;
        assert_eq!(
            evaluate_capture_endpoint(&ep, &data).reason,
            Some("ineligible")
        );
        let mut broken_ep = ep.clone();
        broken_ep.parent = Some(crate::wasapi::endpoints::Parent {
            working: false,
            ..crate::wasapi::endpoints::Parent::default()
        });
        assert_eq!(
            evaluate_capture_endpoint(&broken_ep, &capture_reg_data()).reason,
            Some("ineligible")
        );
        let mut data = capture_reg_data();
        data.capture_modes_well_formed = false;
        assert_eq!(
            evaluate_capture_endpoint(&ep, &data).reason,
            Some("ineligible")
        );
    }

    fn good_reg_data() -> EndpointRegData {
        EndpointRegData {
            combined_bluetooth: false,
            has_fx_properties: true,
            disable_sysfx: FxValue::Absent,
            effect_pack_active: FxValue::Absent,
            composite_efx: FxValue::Present(vec![CLSID_RENDER_APO.to_owned()]),
            single_efx: FxValue::Absent,
            efx_modes: FxValue::Present(vec![crossfx_core::apo::MODE_DEFAULT.to_owned()]),
            context_key: true,
        }
    }

    #[test]
    fn helper_eligibility_rules_exclude_combined_bluetooth_missing_fx_and_bad_lists() {
        let ep = speakers();
        let mut machine = |_: &str| false;
        let state = probe_endpoint(&ep, &good_reg_data(), &mut machine).expect("eligible");
        assert!(state.lists_clsid && state.context);
        assert!(!state.enhancements_off && !state.effect_pack);

        let mut combined = good_reg_data();
        combined.combined_bluetooth = true;
        assert!(probe_endpoint(&ep, &combined, &mut machine).is_none());

        let mut no_fx = good_reg_data();
        no_fx.has_fx_properties = false;
        assert!(probe_endpoint(&ep, &no_fx, &mut machine).is_none());

        // Malformed list type.
        let mut malformed = good_reg_data();
        malformed.composite_efx = FxValue::Malformed;
        assert!(probe_endpoint(&ep, &malformed, &mut machine).is_none());

        // Modes list without DEFAULT.
        let mut no_default = good_reg_data();
        no_default.efx_modes =
            FxValue::Present(vec!["{4780004e-7133-41d8-8c74-660dadd2c0ee}".to_owned()]);
        assert!(probe_endpoint(&ep, &no_default, &mut machine).is_none());

        // Vendor composite without a modes list.
        let mut vendor_no_modes = good_reg_data();
        vendor_no_modes.composite_efx = FxValue::Present(vec![
            CLSID_RENDER_APO.to_owned(),
            "{62dc1a93-ae24-464c-a43e-452f824c4250}".to_owned(),
        ]);
        vendor_no_modes.efx_modes = FxValue::Absent;
        assert!(probe_endpoint(&ep, &vendor_no_modes, &mut machine).is_none());

        // Single-only list with an unregistered vendor fails the copy bound; a registered one
        // passes (and is not "listed" until we write the composite).
        let vendor = "{62dc1a93-ae24-464c-a43e-452f824c4250}".to_owned();
        let mut single_only = good_reg_data();
        single_only.composite_efx = FxValue::Absent;
        single_only.single_efx = FxValue::Present(vec![vendor.clone()]);
        single_only.efx_modes = FxValue::Absent;
        let mut none_registered = |_: &str| false;
        assert!(probe_endpoint(&ep, &single_only, &mut none_registered).is_none());
        let mut all_registered = |cls: &str| cls == vendor;
        let state = probe_endpoint(&ep, &single_only, &mut all_registered).expect("copy bound ok");
        assert!(!state.lists_clsid);
    }

    #[test]
    fn com_registration_requires_the_compiled_x64_dll_and_audio_engine_key() {
        let compiled = Path::new(r"C:\Program Files\CrossFX\crossfx_apo.dll");
        let ok = |_: &Path| true;
        assert!(com_registration_ok_with(
            Some(r"C:\Program Files\CrossFX\crossfx_apo.dll"),
            compiled,
            true,
            ok
        ));
        assert!(com_registration_ok_with(
            Some("  \"c:\\program files\\crossfx\\CROSSFX_APO.DLL\"  "),
            compiled,
            true,
            ok
        ));
        // A foreign existing file named by a stale/hijacked value is broken registration.
        assert!(!com_registration_ok_with(
            Some(r"C:\Windows\System32\other.dll"),
            compiled,
            true,
            ok
        ));
        // Missing value, missing AudioEngine key and a failed DLL check (non-PE/ARM64/x86)
        // all fail closed.
        assert!(!com_registration_ok_with(None, compiled, true, ok));
        assert!(!com_registration_ok_with(
            Some(r"C:\Program Files\CrossFX\crossfx_apo.dll"),
            compiled,
            false,
            ok
        ));
        assert!(!com_registration_ok_with(
            Some(r"C:\Program Files\CrossFX\crossfx_apo.dll"),
            compiled,
            true,
            |_| false
        ));
        // The real DLL check needs the file to exist and be an x64 PE; a non-existent path fails.
        // Do not use `compiled` here: once 1.2 is installed the real DLL exists and is native x64.
        assert!(!crossfx_core::apo::dll_is_native_x64(Path::new(
            r"C:\Program Files\CrossFX\crossfx_apo_missing_for_test.dll"
        )));
    }

    #[test]
    fn terminal_heartbeat_states_are_loaded_and_not_negative_load_evidence() {
        for (state, terminal) in [
            (ApoAckState::Processing, false),
            (ApoAckState::PassThrough, false),
            (ApoAckState::Disengaged, false),
            (ApoAckState::UnsupportedFormat, true),
            (ApoAckState::OutOfMemory, true),
            (ApoAckState::FxSoundEndpoint, true),
        ] {
            let hb = ApoHeartbeat {
                state,
                ..ApoHeartbeat::default()
            };
            assert_eq!(heartbeat_terminal(&hb), terminal, "{state:?}");
        }
    }

    #[test]
    fn disable_sysfx_falls_back_to_endpoint_properties_and_states_are_reported() {
        let dword = |value: u32| -> Result<Option<(REG_VALUE_TYPE, Vec<u8>)>, u32> {
            Ok(Some((REG_DWORD, value.to_le_bytes().to_vec())))
        };
        // Absent in FxProperties, 1 in Properties -> enhancements off.
        assert_eq!(read_disable_sysfx(Ok(None), dword(1)), FxValue::Present(1));
        // Present in FxProperties wins over Properties.
        assert_eq!(read_disable_sysfx(dword(0), dword(1)), FxValue::Present(0));
        // Wrong type is malformed; read errors fail closed.
        assert_eq!(
            read_disable_sysfx(Ok(Some((REG_SZ, Vec::new()))), Ok(None)),
            FxValue::Malformed
        );
        assert_eq!(read_disable_sysfx(Err(5), Ok(None)), FxValue::Malformed);

        let ep = speakers();
        let mut machine = |_: &str| false;
        let mut disabled = good_reg_data();
        disabled.disable_sysfx = FxValue::Present(1);
        let state = probe_endpoint(&ep, &disabled, &mut machine).expect("state counted");
        assert!(
            state.enhancements_off && !state.effect_pack && state.lists_clsid,
            "enhancements off still reports a listed CLSID (residue for path U and Remove APO)"
        );

        let mut pack = good_reg_data();
        pack.effect_pack_active = FxValue::Present(true);
        let state = probe_endpoint(&ep, &pack, &mut machine).expect("state counted");
        assert!(state.effect_pack && !state.enhancements_off && state.lists_clsid);

        // A disabled endpoint with no composite list is not listed.
        let mut disabled_unlisted = good_reg_data();
        disabled_unlisted.disable_sysfx = FxValue::Present(1);
        disabled_unlisted.composite_efx = FxValue::Absent;
        let state = probe_endpoint(&ep, &disabled_unlisted, &mut machine).expect("state counted");
        assert!(state.enhancements_off && !state.lists_clsid);

        // Effect pack: name present + enabled 1 -> active; name present + enabled absent -> off;
        // name absent -> absent; wrong type -> malformed.
        let name_present = Ok(Some((
            REG_SZ,
            "Pack".encode_utf16().flat_map(u16::to_le_bytes).collect(),
        )));
        assert_eq!(
            read_effect_pack(name_present.clone(), dword(1)),
            FxValue::Present(true)
        );
        assert_eq!(
            read_effect_pack(name_present.clone(), Ok(None)),
            FxValue::Present(false)
        );
        assert_eq!(read_effect_pack(Ok(None), dword(1)), FxValue::Absent);
        assert_eq!(
            read_effect_pack(name_present, Ok(Some((REG_SZ, Vec::new())))),
            FxValue::Malformed
        );
    }

    fn probe_env(com_ok: bool) -> ProbeEnvironment {
        ProbeEnvironment {
            windows_11: true,
            arm64: false,
            installed: true,
            smart_app_control: false,
            console: true,
            com_ok,
            com_residue: true,
            removed_by_user: false,
            restart_pending: false,
            state_registered: true,
        }
    }

    #[test]
    fn mixed_disabled_or_pack_listed_endpoint_does_not_make_a_runnable_unlisted_endpoint_usable() {
        use crossfx_core::audio_mode::Reason;
        let listed_ep = speakers();
        let unlisted_ep = endpoint(
            "{0.0.0.00000000}.{22222222-3333-4444-5555-555555555555}",
            OUT,
            "Headphones (Realtek(R) Audio)",
            "Headphones",
            "Realtek(R) Audio",
        );
        let mut machine = |_: &str| false;
        for disabled in [true, false] {
            let mut listed_data = good_reg_data();
            if disabled {
                listed_data.disable_sysfx = FxValue::Present(1);
            } else {
                listed_data.effect_pack_active = FxValue::Present(true);
            }
            let mut runnable_unlisted = good_reg_data();
            runnable_unlisted.composite_efx = FxValue::Absent;
            let listed_state =
                probe_endpoint(&listed_ep, &listed_data, &mut machine).expect("listed eligible");
            let unlisted_state = probe_endpoint(&unlisted_ep, &runnable_unlisted, &mut machine)
                .expect("unlisted runnable eligible");
            assert!(listed_state.lists_clsid && listed_state.context);
            assert!(
                !unlisted_state.lists_clsid
                    && !unlisted_state.enhancements_off
                    && !unlisted_state.effect_pack
            );
            assert!(
                listed_state.enhancements_off != listed_state.effect_pack,
                "one listed endpoint is disabled or effect-pack"
            );
            let mut summary = ProbeSummary::default();
            summary.add(&listed_ep.id, listed_state);
            summary.add(&unlisted_ep.id, unlisted_state);
            let probe = summary.finish(probe_env(true));
            assert!(
                !probe.facts.registered,
                "disabled={disabled}: a healthy disabled/pack listing is not a runnable target"
            );
            assert_eq!(
                probe.facts.reason(),
                Some(Reason::ApoNotSetUp),
                "disabled={disabled}: not falsely usable"
            );
            assert!(
                probe.facts.registration_present,
                "disabled={disabled}: Remove APO stays available for the listed residue"
            );
            assert!(
                probe.registered.is_empty(),
                "disabled={disabled}: no target"
            );
            assert_eq!(probe.listed, vec![listed_ep.id.clone()]);
            assert!(probe.missing_context.is_empty());
            assert!(probe.com_ok, "disabled={disabled}: healthy COM/DLL");
            assert!(
                !probe.facts.enhancements_off && !probe.facts.effect_pack,
                "disabled={disabled}: mixed endpoints are not all one blocked state"
            );
            // With only the registered endpoint in that state, the specific blocked reason is
            // shown (never usable), registration residue remains, and no target is listed.
            let mut lonely = ProbeSummary::default();
            lonely.add(&listed_ep.id, listed_state);
            let probe = lonely.finish(probe_env(true));
            assert!(!probe.facts.registered);
            assert_eq!(
                probe.facts.reason(),
                Some(if disabled {
                    Reason::EnhancementsDisabled
                } else {
                    Reason::EffectPack
                }),
                "disabled={disabled}"
            );
            assert!(probe.facts.registration_present);
            assert!(probe.registered.is_empty());
            assert_eq!(probe.listed, vec![listed_ep.id.clone()]);
        }

        // A runnable listed endpoint with healthy COM/DLL is a usable target...
        let runnable = probe_endpoint(&listed_ep, &good_reg_data(), &mut machine).expect("listed");
        let mut summary = ProbeSummary::default();
        summary.add(&listed_ep.id, runnable);
        let probe = summary.finish(probe_env(true));
        assert!(probe.facts.registered);
        assert_eq!(probe.facts.reason(), None);
        assert_eq!(probe.registered, vec![listed_ep.id.clone()]);
        assert!(probe.dropped.is_empty());
        // ...and one whose list has lost our CLSID, its context key left, was set up once...
        let mut data = good_reg_data();
        data.composite_efx = FxValue::Absent;
        let mut summary = ProbeSummary::default();
        let gone = probe_endpoint(&listed_ep, &data, &mut machine).expect("eligible");
        summary.add(&listed_ep.id, gone);
        data.context_key = false;
        let never = probe_endpoint(&unlisted_ep, &data, &mut machine).expect("eligible");
        summary.add(&unlisted_ep.id, never);
        assert_eq!(
            summary.finish(probe_env(true)).dropped,
            [listed_ep.id.as_str()]
        );
        // ...but with COM/DLL broken it is not usable, while the listed residue still shows
        // itself so the engine's broken-registration path U can clean it.
        let mut summary = ProbeSummary::default();
        summary.add(&listed_ep.id, runnable);
        let broken = summary.finish(ProbeEnvironment {
            com_residue: false,
            state_registered: false,
            ..probe_env(false)
        });
        assert!(!broken.facts.registered);
        assert_eq!(broken.facts.reason(), Some(Reason::ApoNotSetUp));
        assert!(broken.facts.registration_present);
        assert!(!broken.com_ok);
        assert!(broken.missing_context.is_empty());
    }

    #[test]
    fn device_format_channels_skip_the_serialized_propvariant_header() {
        let mut blob = vec![0x41, 0, 0, 0, 1, 0, 0, 0];
        blob.extend_from_slice(&[
            0xFE, 0xFF, 2, 0, 0x80, 0xBB, 0, 0, 0, 0xEE, 2, 0, 4, 0, 16, 0, 0, 0,
        ]);
        assert_eq!(capture_format_channels(&blob), Some(2));
        assert_eq!(capture_format_channels(&blob[8..]), Some(2));
        blob[10] = 4;
        assert_eq!(capture_format_channels(&blob), Some(4));
        blob.truncate(20);
        assert_eq!(capture_format_channels(&blob), None);
        assert_eq!(capture_format_channels(&[1, 0, 1]), None);
    }
}
