//! Every system call the APO helper makes, behind one trait: the real one is `crate::win`, the
//! tests' is `crate::fake`. The engine (`crate::engine`) and the pure decisions (`crate::decide`)
//! are written against this trait only, so every row of the rev 4 R4-D41 contract — eligibility,
//! write failures, CAS unhook, restart policy, crash recovery — is tested on a fake system and
//! nothing in a test suite touches the real registry, services or devices.
//!
//! Windows only: the crate is empty on every other target.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossfx_hardening::Refusal;
use serde::{Deserialize, Serialize};
use windows_core::Interface as _;

use crate::settings::{Flow, RawValue, Record, RecordRead, SettingKey};

/// A system call failed: the call and its Windows error code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsError {
    /// What was being done (`RegCreateKeyExW`, `CM_Get_DevNode_PropertyW`…).
    pub call: &'static str,
    /// The Windows error code (or an `HRESULT`'s low bits, or 0 for a read-back mismatch).
    pub code: u32,
}

impl OsError {
    /// An error of `call` with `code`.
    #[must_use]
    pub const fn new(call: &'static str, code: u32) -> Self {
        Self { call, code }
    }
}

impl fmt::Display for OsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} failed (Windows error {:#x})", self.call, self.code)
    }
}

impl std::error::Error for OsError {}

/// The machine Windows runs on natively (`IsWow64Process2`'s native machine).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeArch {
    /// x64 (`IMAGE_FILE_MACHINE_AMD64`).
    X64,
    /// ARM64 (`IMAGE_FILE_MACHINE_ARM64`).
    Arm64,
    /// Anything else (or a failed query; fail closed).
    Other,
}

impl NativeArch {
    /// The short name plan/status JSON prints.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::X64 => "x64",
            Self::Arm64 => "arm64",
            Self::Other => "other",
        }
    }
}

/// The state of the `Audiosrv` service and its process id when it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AudiosrvStatus {
    /// `SERVICE_RUNNING`.
    pub running: bool,
    /// The service process id (`SC_STATUS_PROCESS_INFO.dwProcessId`), 0 when stopped.
    pub pid: u32,
}

/// Tolerance for comparing tick-derived boot markers (each computed as `now_filetime -
/// GetTickCount64 * 10_000`). The two queries are sampled separately and ticks are truncated to
/// milliseconds, so the marker can drift by a few milliseconds between runs in the same boot; two
/// seconds absorbs that without confusing a reboot (whose boot markers differ by the old boot's
/// uptime plus the shutdown/reboot time).
pub const BOOT_MARKER_TOLERANCE: u64 = 20_000_000;

/// Whether `stored` (`EngineState.BootId`) and `current` (fresh `HostFacts.boot_marker`) name the
/// same Windows boot, tolerating the millisecond drift of the tick-derived marker.
#[must_use]
pub fn boot_marker_matches(stored: u64, current: u64) -> bool {
    stored.abs_diff(current) <= BOOT_MARKER_TOLERANCE
}

/// Host facts read without changing anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostFacts {
    /// `CurrentBuildNumber`, parsed as a number; `None` when unreadable.
    pub windows_build: Option<u32>,
    /// The native machine (`IsWow64Process2`).
    pub native_arch: NativeArch,
    /// `VerifiedAndReputablePolicyState == 1` (Smart App Control enforcing).
    pub sac_enforcing: bool,
    /// Program Files from the known-folder API — never the environment variable.
    pub program_files: PathBuf,
    /// The active console user's SID (`WTSQuerySessionInformationW` → `LookupAccountNameW` →
    /// `ConvertSidToStringSidW`; SEC-5, never `WTSQueryUserToken`, never `IU`).
    pub console_user_sid: Option<String>,
    /// `%ProgramFiles%\FxSound LLC` exists (the original FxSound installed).
    pub original_fxsound_installed: bool,
    /// A process named `FxSound.exe` runs (fail closed: unreadable process list counts as yes).
    pub original_fxsound_running: bool,
    /// The boot marker as a FILETIME: now - `GetTickCount64` milliseconds (ST-6).
    pub boot_marker: u64,
}

/// A registry value as the COM prior snapshot stores it (exact type and bytes, so that a rollback
/// restores an upgrade's old values byte for byte).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RegData {
    /// `REG_DWORD`.
    Dword(u32),
    /// `REG_QWORD`.
    Qword(u64),
    /// `REG_SZ`.
    Sz(String),
    /// `REG_MULTI_SZ`.
    MultiSz(Vec<String>),
    /// Any other readable type: its type number and bytes.
    Raw {
        /// The `REG_VALUE_TYPE` as a number.
        kind: u32,
        /// The value's bytes.
        bytes: Vec<u8>,
    },
}

/// The CLSID key's default value text for the capture APO "CrossFX microphone".
pub const COM_CAPTURE_FRIENDLY_NAME: &str = "CrossFX Microphone Audio Processing Object";

/// The COM/AudioEngine state a capture registration wants for `dll_path` (same value layout as
/// the render object, its own CLSID keys and friendly name).
#[must_use]
pub fn desired_capture_com_state(dll_path: &str) -> ComState {
    let mut desired = desired_com_state(dll_path);
    desired.clsid_default = Some(COM_CAPTURE_FRIENDLY_NAME.to_owned());
    desired
}

/// One capture (microphone) endpoint's snapshot as capture eligibility reads it (rev 4 §6.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureEndpointSnapshot {
    /// The endpoint GUID key name under `MMDevices\Audio\Capture`.
    pub guid: String,
    /// `PKEY_Device_FriendlyName` of the endpoint.
    pub friendly_name: String,
    /// `PKEY_DeviceInterface_FriendlyName`, the adapter's name.
    pub adapter_name: String,
    /// `DEVPKEY_Device_EnumeratorName` of the parent devnode behind `SWD\MMDEVAPI\{id}`.
    pub enumerator: String,
    /// `DEVPKEY_Device_Service` of that parent devnode.
    pub service: Option<String>,
    /// Hardware ids of that parent devnode.
    pub hardware_ids: Vec<String>,
    /// Compatible ids of that parent devnode.
    pub compatible_ids: Vec<String>,
    /// The parent devnode is started without a problem.
    pub devnode_working: bool,
    /// The endpoint key has an `FxProperties` subkey.
    pub has_fx_properties: bool,
    /// `PKEY_AudioEndpoint_Disable_SysFx` (FxProperties first, then Properties).
    pub disable_sysfx: FxValue<u32>,
    /// The selected effect pack's name (`{d04e05a6-…},27`).
    pub effect_pack_name: FxValue<String>,
    /// The effect pack is enabled (`{d04e05a6-…},28 == 1`).
    pub effect_pack_active: FxValue<bool>,
    /// Combined Bluetooth endpoint (`Properties` `{b3f8fa53-…},41` present).
    pub combined_bluetooth: bool,
    /// Every `{d04e05a6-…}` capture CLSID list keyed by PID (`1`, `2`, `5..=20`): `,14` is the
    /// composite MFX list we write; the others must be empty.
    pub clsid_lists: BTreeMap<u32, FxValue<Vec<String>>>,
    /// The MFX composite list (`{d04e05a6-…},14`), the same value as `clsid_lists[14]`.
    pub composite_mfx: FxValue<Vec<String>>,
    /// The capture mode list `{d3993a3f-…},6`.
    pub capture_modes: FxValue<Vec<String>>,
    /// Device format channel count from the endpoint store's `Properties` (WAVEFORMATEX).
    pub format_channels: FxValue<u32>,
    /// `FxProperties\{APO_CONTEXT_GUID}` exists.
    pub context_key_present: bool,
    /// The device's container id, the same in every port when the device has a serial number.
    pub container_id: Option<String>,
    /// `DeviceState` says the device is connected now (active, or merely disabled by the user).
    pub present: bool,
}

impl CaptureEndpointSnapshot {
    /// Whether `pid`'s capture CLSID list is absent or empty; malformed or non-empty is `false`.
    #[must_use]
    pub fn list_is_empty(&self, pid: u32) -> bool {
        match self.clsid_lists.get(&pid) {
            None | Some(FxValue::Absent) => true,
            Some(FxValue::Present(list)) => list.is_empty(),
            Some(FxValue::Malformed) => false,
        }
    }
}

/// The COM registration of CrossFX's fixed CLSID (`Classes\CLSID\{CLSID}` and
/// `Classes\AudioEngine\AudioProcessingObjects\{CLSID}`): the current state or a saved prior state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComState {
    /// `Classes\CLSID\{CLSID}` key exists.
    pub clsid_key_exists: bool,
    /// Its default value.
    pub clsid_default: Option<String>,
    /// `…\{CLSID}\InprocServer32` key exists.
    pub inproc_key_exists: bool,
    /// `InprocServer32`'s default value (the DLL path).
    pub inproc_default: Option<String>,
    /// `InprocServer32`'s `ThreadingModel`.
    pub threading_model: Option<String>,
    /// `Classes\AudioEngine\AudioProcessingObjects\{CLSID}` key exists.
    pub audio_engine_key_exists: bool,
    /// Its fixed values we write, each by name (`None` = value absent). The map always names every
    /// value of [`COM_AUDIO_ENGINE_VALUE_NAMES`] when read from a real system.
    pub audio_engine_values: BTreeMap<String, Option<RegData>>,
}

/// The fixed `AudioEngine\AudioProcessingObjects\{CLSID}` values the helper writes, by name.
pub const COM_AUDIO_ENGINE_VALUE_NAMES: [&str; 12] = [
    "FriendlyName",
    "Copyright",
    "MajorVersion",
    "MinorVersion",
    "Flags",
    "MinInputConnections",
    "MaxInputConnections",
    "MinOutputConnections",
    "MaxOutputConnections",
    "MaxInstances",
    "NumAPOInterfaces",
    "APOInterface0",
];

/// The CLSID key's default value text.
pub const COM_FRIENDLY_NAME: &str = "CrossFX Audio Processing Object";
/// `InprocServer32`'s `ThreadingModel`.
pub const COM_THREADING_MODEL: &str = "Both";
/// `Copyright` of the AudioEngine entry.
pub const COM_COPYRIGHT: &str = "AGPL-3.0-or-later";

/// The `IAudioProcessingObject` IID in braced registry form, taken from the Windows bindings
/// (`windows_core::Interface::IID` formatted by `Debug`, wrapped in braces) — never typed by hand.
#[must_use]
pub fn apo_interface_iid() -> String {
    format!(
        "{{{:?}}}",
        windows::Win32::Media::Audio::Apo::IAudioProcessingObject::IID
    )
}

/// The COM/AudioEngine state a full registration wants for `dll_path`.
#[must_use]
pub fn desired_com_state(dll_path: &str) -> ComState {
    let mut values: BTreeMap<String, Option<RegData>> = BTreeMap::new();
    let mut put = |name: &str, value: RegData| {
        values.insert(name.to_owned(), Some(value));
    };
    put("FriendlyName", RegData::Sz(COM_FRIENDLY_NAME.to_owned()));
    put("Copyright", RegData::Sz(COM_COPYRIGHT.to_owned()));
    put("MajorVersion", RegData::Dword(1));
    put("MinorVersion", RegData::Dword(0));
    put("Flags", RegData::Dword(0x0E));
    put("MinInputConnections", RegData::Dword(1));
    put("MaxInputConnections", RegData::Dword(1));
    put("MinOutputConnections", RegData::Dword(1));
    put("MaxOutputConnections", RegData::Dword(1));
    put("MaxInstances", RegData::Dword(u32::MAX));
    put("NumAPOInterfaces", RegData::Dword(1));
    put("APOInterface0", RegData::Sz(apo_interface_iid()));
    ComState {
        clsid_key_exists: true,
        clsid_default: Some(COM_FRIENDLY_NAME.to_owned()),
        inproc_key_exists: true,
        inproc_default: Some(dll_path.to_owned()),
        threading_model: Some(COM_THREADING_MODEL.to_owned()),
        audio_engine_key_exists: true,
        audio_engine_values: values,
    }
}

/// Whether `current` has every value [`desired_com_state`] asks for.
#[must_use]
pub fn com_matches(current: &ComState, desired: &ComState) -> bool {
    current.clsid_key_exists
        && current.clsid_default == desired.clsid_default
        && current.inproc_key_exists
        && current.inproc_default == desired.inproc_default
        && current.threading_model == desired.threading_model
        && current.audio_engine_key_exists
        && COM_AUDIO_ENGINE_VALUE_NAMES.iter().all(|name| {
            let want = desired.audio_engine_values.get(*name).cloned().flatten();
            let got = current.audio_engine_values.get(*name).cloned().flatten();
            got == want
        })
}

/// Whether `current` equals the snapshot `prior` for every field `restore_com_state` restores.
#[must_use]
pub fn com_equals_prior(prior: &ComState, current: &ComState) -> bool {
    prior.clsid_key_exists == current.clsid_key_exists
        && prior.clsid_default == current.clsid_default
        && prior.inproc_key_exists == current.inproc_key_exists
        && prior.inproc_default == current.inproc_default
        && prior.threading_model == current.threading_model
        && prior.audio_engine_key_exists == current.audio_engine_key_exists
        && COM_AUDIO_ENGINE_VALUE_NAMES.iter().all(|name| {
            let want = prior.audio_engine_values.get(*name).cloned().flatten();
            let got = current.audio_engine_values.get(*name).cloned().flatten();
            got == want
        })
}

/// Whether any of our COM/AudioEngine keys exists.
#[must_use]
pub const fn com_present(state: &ComState) -> bool {
    state.clsid_key_exists || state.inproc_key_exists || state.audio_engine_key_exists
}

/// A property value as the endpoint reader found it: absent, well-formed, or malformed/unreadable
/// (wrong type, unreadable bytes — fail closed).
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum FxValue<T> {
    /// The value is not there.
    Absent,
    /// The value is there and has the expected type.
    Present(T),
    /// The value exists with a wrong type or could not be read.
    Malformed,
}

/// One render endpoint's snapshot as the eligibility, removal and restart checks read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointSnapshot {
    /// The endpoint GUID key name, `{xxxxxxxx-…}` (the `MMDevices\Audio\Render\{guid}` name).
    pub guid: String,
    /// `PKEY_Device_FriendlyName` of the endpoint (or its description).
    pub friendly_name: String,
    /// `PKEY_DeviceInterface_FriendlyName`, the adapter's name (for `fxvad::classify`).
    pub adapter_name: String,
    /// `DEVPKEY_Device_EnumeratorName` of the parent devnode behind `SWD\MMDEVAPI\{id}`.
    pub enumerator: String,
    /// `DEVPKEY_Device_Service` of that parent devnode.
    pub service: Option<String>,
    /// `DEVPKEY_Device_HardwareIds` of that parent devnode.
    pub hardware_ids: Vec<String>,
    /// `DEVPKEY_Device_CompatibleIds` of that parent devnode.
    pub compatible_ids: Vec<String>,
    /// The parent devnode is started without a problem (`CM_Get_DevNode_Status`: problem 0).
    pub devnode_working: bool,
    /// The endpoint key has a `FxProperties` subkey.
    pub has_fx_properties: bool,
    /// `PKEY_AudioEndpoint_Disable_SysFx`: `FxProperties` first; if absent, the endpoint
    /// `Properties` key's value of the same name (correction 2). `1` = enhancements off.
    pub disable_sysfx: FxValue<u32>,
    /// The effect pack is active (`{d04e05a6-…},27` present and `,28` == 1).
    pub effect_pack_active: FxValue<bool>,
    /// Combined Bluetooth endpoint (`Properties` `{b3f8fa53-…},41` present): excluded in 1.2.0.
    pub combined_bluetooth: bool,
    /// `PKEY_CompositeFX_EndpointEffectClsid` (`{d04e05a6-…},15`): the EFX composite.
    pub composite_efx: FxValue<Vec<String>>,
    /// `PKEY_FX_EndpointEffectClsid` (`{d04e05a6-…},7`): the EFX single list (never written).
    pub single_efx: FxValue<Vec<String>>,
    /// `PKEY_EFX_ProcessingModes_Supported_For_Streaming` (`{d3993a3f-…},7`).
    pub efx_modes: FxValue<Vec<String>>,
    /// `PKEY_CompositeFX_ModeEffectClsid` (`{d04e05a6-…},14`), read only for the removal rescan.
    pub composite_mfx: FxValue<Vec<String>>,
    /// `PKEY_FX_ModeEffectClsid` (`{d04e05a6-…},6`), read only for the removal rescan.
    pub single_mfx: FxValue<Vec<String>>,
    /// `FxProperties\{APO_CONTEXT_GUID}` exists.
    pub context_key_present: bool,
}

/// Read-only DLL facts: the final DLL and the staged `.new` file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DllStatus {
    /// `<ProgramFiles>\CrossFX\crossfx_apo.dll` exists.
    pub final_exists: bool,
    /// Its PE machine equals the native machine.
    pub final_pe_ok: bool,
    /// `<ProgramFiles>\CrossFX\crossfx_apo.dll.new` exists.
    pub staged_exists: bool,
    /// The staged file's PE machine equals the native machine.
    pub staged_pe_ok: bool,
}

/// What finalizing the DLL before a register/repair mutation gave (SEC-10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DllFinalize {
    /// The final DLL was there with the native machine.
    Ready,
    /// A staged `.new` was verified and renamed into place (the old file, if any, became `.old`).
    Replaced,
    /// Neither the final nor the staged file exists.
    Missing,
    /// A file exists but its PE machine is not the native machine (or is not a PE file).
    WrongPe,
}

impl DllFinalize {
    /// Whether the final DLL is in place with the native machine.
    #[must_use]
    pub const fn is_ok(self) -> bool {
        matches!(self, Self::Ready | Self::Replaced)
    }
}

/// What creating/verifying the CAPX context keys gave (SEC-5, correction 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ContextResult {
    /// `FxProperties\{APO_CONTEXT_GUID}` existed before this call.
    pub existed: bool,
    /// Something changed: the base key was created, a subkey was made, or a DACL differed and was
    /// reset and read back.
    pub changed: bool,
}

/// The parsed admin-only journal value (`HKLM\SOFTWARE\CrossFX\Engine` `JournalJson`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// The journal record was being composed, nothing written yet.
    Preparing,
    /// `register` or `repair` was writing COM, context keys or endpoint lists.
    Registering,
    /// `repair` was writing COM, context keys or endpoint lists.
    Repairing,
    /// `remove` was unhooking endpoints.
    Removing,
    /// `unhook` was unhooking endpoints.
    Unhooking,
    /// Every step finished (or phase 2 is deferred with `pending_removal` in `EngineState`).
    Done,
    /// The run rolled its own partial writes back.
    RolledBack,
}

/// One endpoint's journal record: what the composite list and modes list held before our first
/// write, what we wrote, and whether the context keys were created (rev 4 R4-D41).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndpointEntry {
    /// Always `"render"` (the render APO only).
    pub flow: String,
    /// The endpoint GUID key name.
    pub guid: String,
    /// The compiled-in composite key (`{d04e05a6-…},15`).
    pub composite_key: String,
    /// The composite list before our write (`None` = absent/empty).
    pub composite_prior: Option<Vec<String>>,
    /// The composite list we wrote.
    pub composite_written: Vec<String>,
    /// The compiled-in EFX modes key (`{d3993a3f-…},7`).
    pub modes_key: String,
    /// The modes list before our write (`None` = absent/empty).
    pub modes_prior: Option<Vec<String>>,
    /// The modes list we created (`None` = we did not create one).
    pub modes_written: Option<Vec<String>>,
    /// Our run created the context key (it did not exist before).
    pub context_created: bool,
    /// The context key existed before our run.
    pub context_prior_existed: bool,
    /// The run id that added CrossFX's CLSID to this endpoint (for `--record-id` rollback).
    pub added_by: String,
}

/// The write-ahead journal value (admin-only key `HKLM\SOFTWARE\CrossFX\Engine`, value
/// `JournalJson`, REG_SZ JSON). One record; every step is idempotent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Journal {
    /// Format version: 1.
    pub schema: u32,
    /// The helper version that last wrote the journal.
    pub version: String,
    /// The run that last wrote it.
    pub run_id: String,
    /// Where the last run stopped.
    pub stage: Stage,
    /// The compiled-in DLL path recorded at registration.
    pub dll_path: String,
    /// CrossFX's capture COM/AudioEngine registration was written by some run of this journal.
    #[serde(default)]
    pub capture_com_written: bool,
    /// The capture COM/AudioEngine state before the first capture COM write.
    #[serde(default)]
    pub capture_com_prior: Option<ComState>,
    /// The run id that last wrote the capture COM/AudioEngine registration.
    #[serde(default)]
    pub capture_com_changed_by_run: Option<String>,
    /// CrossFX's COM/AudioEngine registration was written by some run of this journal.
    pub com_written: bool,
    /// The COM/AudioEngine state before the first COM write of [`Self::com_changed_by_run`]
    /// (SEC-8: values and whether the keys existed).
    pub com_prior: Option<ComState>,
    /// The run id that last wrote COM/AudioEngine (whose rollback restores [`Self::com_prior`]).
    pub com_changed_by_run: Option<String>,
    /// The run id that first added COM/AudioEngine in this journal.
    pub com_added_by: Option<String>,
    /// The run id that created `EngineState` (removed by its rollback when no earlier journal).
    pub engine_state_created_by: Option<String>,
    /// The run id that created this journal record.
    pub journal_created_by: String,
    /// One entry per endpoint we wrote (or adopted) for removal's CAS restore. Render entries
    /// have `flow = "render"`; capture entries have `flow = "capture"` and the capture keys.
    pub endpoints: Vec<EndpointEntry>,
}

impl Journal {
    /// Whether an entry records a playback registration. The journal is shared with the capture
    /// APO, so "has entries" alone says nothing about the render APO: a journal holding only the
    /// microphone must never read as an earlier render registration.
    #[must_use]
    pub fn has_render_entries(&self) -> bool {
        self.endpoints.iter().any(|entry| entry.flow != "capture")
    }
}

/// The journal value's format version this helper writes and reads.
pub const JOURNAL_SCHEMA: u32 = 1;

/// The result of reading the admin-only journal key without creating it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum JournalRead {
    /// No key or no `JournalJson` value.
    Absent,
    /// A parsed value; the engine validates its schema and compiled-in keys.
    Present(Journal),
    /// The value exists but its type is wrong, it is not JSON, or it is not a known format.
    Tampered,
}

/// The compact readable `HKLM\SOFTWARE\CrossFX\EngineState` (protected, Users read; created by
/// `register`/`repair`, and by `remove` where it must record `RemovedByUser` — correction 4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineState {
    /// `Registered` (DWORD 0/1).
    pub registered: bool,
    /// `RegisteredBy` (SZ: run id).
    pub registered_by: String,
    /// `Version` (SZ: the helper/CrossFX version).
    pub version: String,
    /// `At` (QWORD: UTC FILETIME of the write).
    pub at: u64,
    /// `RestartPending` (DWORD 0/1).
    pub restart_pending: bool,
    /// `RemovedByUser` (DWORD 0/1).
    pub removed_by_user: bool,
    /// `AudiosrvPid` (DWORD).
    pub audiosrv_pid: u32,
    /// `BootId` (QWORD: the helper's `GetTickCount64`-derived boot FILETIME).
    pub boot_id: u64,
    /// `LastOutcome` (SZ: `registered|partial|nothing|removed|rolled_back|failed|pending_removal`).
    pub last_outcome: String,
    /// `LastError` (SZ: empty or the failed step's short code; never a path or a secret).
    pub last_error: String,
    /// Separate capture-APO pending-add flag (DWORD 0/1): a capture registration was written
    /// under the running Audiosrv instance and Windows has not rebuilt its audio graphs since.
    /// Keyed to `capture_audiosrv_pid` and `capture_boot_id`; never makes render `restart_pending`.
    #[serde(default)]
    pub capture_restart_pending: bool,
    /// `CaptureAudiosrvPid` (DWORD): Audiosrv instance the capture pending flag belongs to.
    #[serde(default)]
    pub capture_audiosrv_pid: u32,
    /// `CaptureBootId` (QWORD): boot marker the capture pending flag belongs to.
    #[serde(default)]
    pub capture_boot_id: u64,
    /// `PendingRemoval` (DWORD 0/1): phase 1 cleared the endpoint lists, phase 2 (COM, context
    /// keys, journal, state) waits for a successful Audiosrv restart.
    pub pending_removal: bool,
    /// `PendingRemoveFiles` (DWORD 0/1): the pending removal was created by the uninstallers'
    /// `unhook --restart-audio`; the scheduled finalizer also removes the APO helper and DLL files
    /// after it exits. False for the app's `remove` (its finalizer cleans registry/journal/state
    /// only and leaves the app's files).
    pub pending_remove_files: bool,
}

impl EngineState {
    /// The fresh state a run writes when the key did not exist yet.
    #[must_use]
    pub fn fresh(version: &str, at: u64, audiosrv_pid: u32, boot_id: u64) -> Self {
        Self {
            registered: false,
            registered_by: String::new(),
            version: version.to_owned(),
            at,
            restart_pending: false,
            removed_by_user: false,
            audiosrv_pid,
            boot_id,
            last_outcome: "nothing".to_owned(),
            last_error: String::new(),
            capture_restart_pending: false,
            capture_audiosrv_pid: 0,
            capture_boot_id: 0,
            pending_removal: false,
            pending_remove_files: false,
        }
    }
}

/// Outcome value names of `EngineState::LastOutcome`.
pub const OUTCOME_REGISTERED: &str = "registered";
/// Some eligible endpoints failed; the good ones stay registered.
pub const OUTCOME_PARTIAL: &str = "partial";
/// Nothing to do.
pub const OUTCOME_NOTHING: &str = "nothing";
/// `remove` finished.
pub const OUTCOME_REMOVED: &str = "removed";
/// A rollback undid a run's additions.
pub const OUTCOME_ROLLED_BACK: &str = "rolled_back";
/// A run failed (and rolled back what it could).
pub const OUTCOME_FAILED: &str = "failed";
/// Phase 1 cleared the endpoint lists; phase 2 waits for an Audiosrv restart.
pub const OUTCOME_PENDING_REMOVAL: &str = "pending_removal";

/// One of the four render endpoint FX lists the removal rescan may clean of our CLSID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FxList {
    /// Combined EFX composite list (`{d04e05a6-…},15`): the only list registration writes.
    CompositeEfx,
    /// EFX single list (`{d04e05a6-…},7`): never written by registration.
    SingleEfx,
    /// MFX composite list (`{d04e05a6-…},14`): read/cleaned only by bounded removal rescan.
    CompositeMfx,
    /// MFX single list (`{d04e05a6-…},6`): read/cleaned only by bounded removal rescan.
    SingleMfx,
}

impl FxList {
    /// All four lists, in the deterministic scan order.
    pub const ALL: [Self; 4] = [
        Self::CompositeEfx,
        Self::SingleEfx,
        Self::CompositeMfx,
        Self::SingleMfx,
    ];

    /// The snapshot field of this list.
    #[must_use]
    pub const fn value(self, ep: &EndpointSnapshot) -> &FxValue<Vec<String>> {
        match self {
            Self::CompositeEfx => &ep.composite_efx,
            Self::SingleEfx => &ep.single_efx,
            Self::CompositeMfx => &ep.composite_mfx,
            Self::SingleMfx => &ep.single_mfx,
        }
    }
}

/// The helper's view of the system.
pub trait Os {
    // ---- read-only facts ----

    /// Host facts: Windows build, native machine, SAC, Program Files, console user SID, original
    /// FxSound installed/running, boot marker.
    ///
    /// # Errors
    /// A read failed.
    fn host_facts(&mut self) -> Result<HostFacts, OsError>;
    /// `Audiosrv`'s state and process id (`QueryServiceStatusEx`).
    ///
    /// # Errors
    /// The query failed.
    fn audiosrv_status(&mut self) -> Result<AudiosrvStatus, OsError>;
    /// Read-only DLL facts for `path` (final and `.new` PE headers only, first 4 KiB).
    ///
    /// # Errors
    /// A file exists but cannot be read.
    fn dll_status(&mut self, path: &Path) -> Result<DllStatus, OsError>;
    /// Every render endpoint `MMDevices\Audio\Render\{guid}` with its PnP parent facts and
    /// `FxProperties` values. Never writes.
    ///
    /// # Errors
    /// The enumeration failed.
    fn list_endpoints(&mut self) -> Result<Vec<EndpointSnapshot>, OsError>;
    /// One render endpoint read afresh (the compare-and-swap re-read); `None` when it is gone.
    ///
    /// # Errors
    /// The read failed.
    fn read_endpoint(&mut self, guid: &str) -> Result<Option<EndpointSnapshot>, OsError>;
    /// Whether `HKLM\SOFTWARE\Classes\CLSID\{clsid}\InprocServer32` exists (the copy bound; false
    /// for a string that is not a braced GUID).
    fn machine_clsid_registered(&mut self, clsid: &str) -> bool;
    /// The current COM/AudioEngine state of CrossFX's fixed CLSID.
    ///
    /// # Errors
    /// The read failed.
    fn read_com_state(&mut self) -> Result<ComState, OsError>;
    /// The saved `audio_mode` of the active console user (`HKEY_USERS\<SID>\Software\CrossFX\Mode`,
    /// value `audio_mode`), read once with error tolerance; `None` when absent or unreadable.
    fn saved_audio_mode(&mut self) -> Option<String>;
    /// Whether any of the endpoints `guids` has an active render session or the check cannot be
    /// made (fail closed: `true` blocks an Audiosrv restart). Fail-closed also when `guids` is
    /// empty (the affected set is then unknown: pending removal/tampered journal) and when the
    /// current process is not in the active console session (e.g. the MSI's LocalSystem action in
    /// session 0 cannot see the console user's audio sessions).
    fn active_render_sessions(&mut self, guids: &[String]) -> bool;
    /// Whether any capture endpoint `guids` has an active recording session or the check cannot
    /// be made (fail closed: `true` blocks an Audiosrv restart); empty `guids` is fail-closed too.
    fn active_capture_sessions(&mut self, guids: &[String]) -> bool;
    /// The fixed `HKLM\SOFTWARE\CrossFX` driver-outcome values as read (64-bit view):
    /// `(FxvadOutcome as u32, FxvadOutcomeTime as u64)`. Errors when a value exists with the wrong
    /// type or cannot be read (fail closed for `register --from-installer --run-start`); missing
    /// values are `Ok((None, ...))`/`Ok((None, None))`. Reads only compiled-in names, never a path.
    ///
    /// # Errors
    /// The registry read failed or a value has an unexpected type.
    fn fxvad_outcome(&mut self) -> Result<(Option<u32>, Option<u64>), OsError>;
    /// Now as a UTC FILETIME.
    fn now_filetime(&mut self) -> u64;
    /// A fresh run id (GUID-like ASCII hex and hyphens).
    fn new_run_id(&mut self) -> String;
    /// Whether the admin-only journal key exists (never reads its value: plan/status must not read
    /// the admin-only journal value as a standard user).
    fn journal_present(&mut self) -> bool;
    /// `EngineState`, read without changing its DACL; `None` when the key is absent.
    ///
    /// # Errors
    /// The read failed.
    fn read_state(&mut self) -> Result<Option<EngineState>, OsError>;
    /// The admin-only journal value, read without creating or changing its key. Mutating verbs
    /// only.
    ///
    /// # Errors
    /// The registry read failed.
    fn read_journal(&mut self) -> Result<JournalRead, OsError>;

    // ---- preconditions of mutating verbs ----

    /// Elevated (exit 10), this image is `<ProgramFiles>\CrossFX\crossfx-apo-setup.exe` (exit 10),
    /// and the APO single-run lock is held within `remaining` (exit 13 when busy/time-out). Held
    /// until the run ends.
    ///
    /// # Errors
    /// The refusal (its [`Refusal::exit_code`] is the helper's exit code).
    fn begin_change(&mut self, remaining: Duration) -> Result<(), Refusal>;

    // ---- changes ----

    /// Finalize the DLL before a register/repair mutation (SEC-10): if `<final>.new` exists,
    /// verify its PE machine is native, rename a final file to `.old` (if any), rename `.new` into
    /// place and verify it; otherwise check the final DLL. Never called by `remove`/`unhook`.
    ///
    /// # Errors
    /// A file operation failed.
    fn finalize_dll(&mut self, path: &Path) -> Result<DllFinalize, OsError>;
    /// Write `EngineState` with its protected Users-read DACL (created or reset and read back).
    ///
    /// # Errors
    /// The write or DACL read-back failed.
    fn write_state(&mut self, state: &EngineState) -> Result<(), OsError>;
    /// Delete `HKLM\SOFTWARE\CrossFX\EngineState` (absent is not an error).
    ///
    /// # Errors
    /// The key could not be deleted.
    fn delete_state(&mut self) -> Result<(), OsError>;
    /// Write the admin-only journal value, flush it and read it back.
    ///
    /// # Errors
    /// The write, DACL read-back or value read-back failed.
    fn write_journal(&mut self, journal: &Journal) -> Result<(), OsError>;
    /// Delete `HKLM\SOFTWARE\CrossFX\Engine` (absent is not an error).
    ///
    /// # Errors
    /// The key could not be deleted.
    fn delete_journal(&mut self) -> Result<(), OsError>;
    /// Write CrossFX's fixed COM and AudioEngine\AudioProcessingObjects values for `dll_path`.
    ///
    /// # Errors
    /// A registry write failed.
    fn write_com(&mut self, dll_path: &str) -> Result<(), OsError>;
    /// Restore the COM/AudioEngine state `prior` exactly (values and key presence; SEC-8).
    ///
    /// # Errors
    /// A registry write/delete failed.
    fn restore_com_state(&mut self, prior: &ComState) -> Result<(), OsError>;
    /// Delete CrossFX's fixed CLSID trees under `Classes\CLSID` and
    /// `Classes\AudioEngine\AudioProcessingObjects`.
    ///
    /// # Errors
    /// A delete failed.
    fn remove_com(&mut self) -> Result<(), OsError>;
    /// Write the composite EFX list (REG_MULTI_SZ) of the render endpoint `guid`.
    ///
    /// # Errors
    /// The write failed.
    fn set_composite(&mut self, guid: &str, values: &[String]) -> Result<(), OsError>;
    /// Delete the composite EFX value of `guid` (absent is not an error).
    ///
    /// # Errors
    /// The delete failed.
    fn delete_composite(&mut self, guid: &str) -> Result<(), OsError>;
    /// Write the EFX modes list (REG_MULTI_SZ) of `guid`.
    ///
    /// # Errors
    /// The write failed.
    fn set_modes(&mut self, guid: &str, values: &[String]) -> Result<(), OsError>;
    /// Delete the EFX modes value of `guid` (absent is not an error).
    ///
    /// # Errors
    /// The delete failed.
    fn delete_modes(&mut self, guid: &str) -> Result<(), OsError>;
    /// Write one of the three FX lists registration never writes (single EFX, composite MFX,
    /// single MFX) as REG_MULTI_SZ; used only by the bounded removal rescan to drop our CLSID
    /// while preserving every foreign entry. (`CompositeEfx` keeps [`Os::set_composite`].)
    ///
    /// # Errors
    /// The write failed.
    fn set_fx_list(&mut self, guid: &str, list: FxList, values: &[String]) -> Result<(), OsError>;
    /// Delete one of the three FX lists registration never writes (absent is not an error).
    ///
    /// # Errors
    /// The delete failed.
    fn delete_fx_list(&mut self, guid: &str, list: FxList) -> Result<(), OsError>;
    /// Create or verify our CAPX context key tree (`FxProperties\{APO_CONTEXT_GUID}` and its
    /// `Default`, `User`, `Volatile` subkeys) with the exact protected SDDL for `sid`, renewing
    /// the DACL of existing keys, resetting a differing DACL and reading it back (SEC-5). Requires
    /// SeRestorePrivilege + SeBackupPrivilege with `REG_OPTION_BACKUP_RESTORE`.
    ///
    /// # Errors
    /// A key or DACL could not be made or read back.
    fn ensure_context_keys(&mut self, guid: &str, sid: &str) -> Result<ContextResult, OsError>;
    /// Delete our context key tree of `guid` (absent is not an error).
    ///
    /// # Errors
    /// A key could not be deleted.
    fn delete_context_keys(&mut self, guid: &str) -> Result<(), OsError>;
    /// Stop and start `Audiosrv` with its active dependent audio services as SCM requires,
    /// restoring those that ran, bounded waits and every result checked; returns the new status.
    ///
    /// # Errors
    /// A step failed (the caller keeps `RestartPending = 1`).
    fn restart_audiosrv(&mut self) -> Result<AudiosrvStatus, OsError>;
    /// Delete the previous `<dll>.old` left by `finalize_dll`, best effort after a successful
    /// Audiosrv restart (SEC-10 / SEC-A8): `Ok(true)` removed, `Ok(false)` absent.
    ///
    /// # Errors
    /// The file exists and could not be removed.
    fn remove_old_dll(&mut self, dll_path: &Path) -> Result<bool, OsError>;
    /// Create/replace the one-time startup task that runs `crossfx-apo-setup.exe finalize` as
    /// SYSTEM (fixed task name, fixed compiled helper path, no arguments; no arbitrary paths or
    /// command line), on battery as well. An existing task is replaced.
    ///
    /// # Errors
    /// The task scheduler call failed.
    fn schedule_finalize_task(&mut self) -> Result<(), OsError>;
    /// Delete the scheduled finalize task if present (absent is not an error).
    ///
    /// # Errors
    /// The task exists and could not be deleted.
    fn delete_finalize_task(&mut self) -> Result<(), OsError>;
    /// Whether CrossFX itself is installed: `crossfx.exe` is in the folder of the APO files. The
    /// uninstallers remove it (or queue it for the restart, which Windows does before any task
    /// starts), so with it there the APO files belong to an installation. `true` when it cannot be
    /// told: files left behind do less harm than files missing.
    fn app_installed(&mut self) -> bool;
    /// Schedule the fixed file cleanup after this process exits (uninstaller-created pending
    /// removal): a system command wrapper (`cmd.exe` from System32) waits briefly and
    /// deletes the fixed APO files under `<ProgramFiles>\CrossFX` — `crossfx-apo-setup.exe`,
    /// `crossfx_apo.dll`, `.new` and `.old`. No path or argument comes from the command line.
    ///
    /// # Errors
    /// The wrapper could not be started.
    fn schedule_file_cleanup_after_exit(&mut self) -> Result<(), OsError>;

    // ---- capture APO "CrossFX microphone" (rev 4 §6.4, W12) ----

    /// Every capture endpoint `MMDevices\Audio\Capture\{guid}` with its PnP parent facts and
    /// `FxProperties` values. Never writes.
    ///
    /// # Errors
    /// The enumeration failed.
    fn list_capture_endpoints(&mut self) -> Result<Vec<CaptureEndpointSnapshot>, OsError>;
    /// One capture endpoint read afresh (CAS re-read); `None` when absent.
    ///
    /// # Errors
    /// The read failed.
    fn read_capture_endpoint(
        &mut self,
        guid: &str,
    ) -> Result<Option<CaptureEndpointSnapshot>, OsError>;
    /// The active console user's `HKCU\Software\CrossFX\Mode` `mic_apo_due` (REG_SZ) read from
    /// `HKEY_USERS\<SID>`: `None` when absent/unreadable or no console user.
    fn read_mic_apo_due(&mut self) -> Option<String>;
    /// The current COM/AudioEngine state of CrossFX's fixed **capture** CLSID.
    ///
    /// # Errors
    /// The read failed.
    fn read_capture_com_state(&mut self) -> Result<ComState, OsError>;
    /// Write the capture CLSID's COM/AudioEngine registration for `dll_path`.
    ///
    /// # Errors
    /// A registry write failed.
    fn write_capture_com(&mut self, dll_path: &str) -> Result<(), OsError>;
    /// Restore the capture COM state `prior` exactly.
    ///
    /// # Errors
    /// A registry write/delete failed.
    fn restore_capture_com_state(&mut self, prior: &ComState) -> Result<(), OsError>;
    /// Delete CrossFX's fixed capture CLSID trees.
    ///
    /// # Errors
    /// A delete failed.
    fn remove_capture_com(&mut self) -> Result<(), OsError>;
    /// Write the capture MFX composite list (`,14`) of capture endpoint `guid`.
    ///
    /// # Errors
    /// The write failed.
    fn set_capture_mfx(&mut self, guid: &str, values: &[String]) -> Result<(), OsError>;
    /// Delete the capture MFX composite value of `guid` (absent is not an error).
    ///
    /// # Errors
    /// The delete failed.
    fn delete_capture_mfx(&mut self, guid: &str) -> Result<(), OsError>;
    /// Write the capture mode list (`{d3993a3f-…},6`) of `guid`.
    ///
    /// # Errors
    /// The write failed.
    fn set_capture_modes(&mut self, guid: &str, values: &[String]) -> Result<(), OsError>;
    /// Delete the capture mode list of `guid` (absent is not an error).
    ///
    /// # Errors
    /// The delete failed.
    fn delete_capture_modes(&mut self, guid: &str) -> Result<(), OsError>;
    /// Create or verify the capture endpoint's protected context key tree/DACL for `sid`.
    ///
    /// # Errors
    /// A key or DACL operation failed.
    fn ensure_capture_context_keys(
        &mut self,
        guid: &str,
        sid: &str,
    ) -> Result<ContextResult, OsError>;
    /// Delete the capture endpoint's context key tree (absent is not an error).
    ///
    /// # Errors
    /// A delete failed.
    fn delete_capture_context_keys(&mut self, guid: &str) -> Result<(), OsError>;
    /// Install the SYSTEM scheduled task `CrossFX Engine Repair` running the fixed hidden verb
    /// `task-c` (fixed compiled helper path, no arguments; fixed name; logon, periodic repetition
    /// and on-demand triggers; IgnoreNew; explicit task SDDL granting `console_sid` read and run plus
    /// SYSTEM and Administrators full control).
    ///
    /// # Errors
    /// The scheduler call failed.
    fn install_engine_repair_task(&mut self, console_sid: &str) -> Result<(), OsError>;
    /// Delete the `CrossFX Engine Repair` task (absent is not an error).
    ///
    /// # Errors
    /// The task exists and could not be deleted.
    fn delete_engine_repair_task(&mut self) -> Result<bool, OsError>;
    /// The active console user's `mic_apo_keep`: microphones that stay registered although another
    /// one is due, because they are only unplugged ([`crossfx_core::apo_vendor::next_keep`]).
    /// `None` when absent or unreadable, which reads as an empty list.
    fn read_mic_apo_keep(&mut self) -> Option<String>;

    // ---- the values of others, changed on the user's word (`crate::settings`) ----

    /// The active console user's `apo_output_due`: the output the app plays to, which the
    /// `--output-…` switches are about. `None` when absent or unreadable.
    fn read_apo_output_due(&mut self) -> Option<String>;
    /// One of the compiled-in endpoint values, as it is; `None` when absent.
    ///
    /// # Errors
    /// The read failed.
    fn read_setting(
        &mut self,
        flow: Flow,
        guid: &str,
        key: SettingKey,
    ) -> Result<Option<RawValue>, OsError>;
    /// Write one of the compiled-in endpoint values as it is, or delete it (`None`). Never makes
    /// a key: an endpoint without the key fails.
    ///
    /// # Errors
    /// The write failed, or the endpoint's key is not there.
    fn write_setting(
        &mut self,
        flow: Flow,
        guid: &str,
        key: SettingKey,
        value: Option<&RawValue>,
    ) -> Result<(), OsError>;
    /// The record of the changed endpoint values, read without creating its key. Only
    /// administrators may write it; anybody may read it, so `plan` works without elevation.
    ///
    /// # Errors
    /// The registry read failed.
    fn read_settings_record(&mut self) -> Result<RecordRead, OsError>;
    /// Write the record, flush it and read it back.
    ///
    /// # Errors
    /// The write, DACL read-back or value read-back failed.
    fn write_settings_record(&mut self, record: &Record) -> Result<(), OsError>;
    /// Delete the record with its key (absent is not an error).
    ///
    /// # Errors
    /// The key could not be deleted.
    fn delete_settings_record(&mut self) -> Result<(), OsError>;
    /// Best-effort on-demand wake of the `CrossFX Engine Repair` task; `false` when the wake
    /// failed (the periodic repetition remains the fallback).
    fn wake_engine_repair_task(&mut self) -> bool;
}
