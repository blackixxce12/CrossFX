//! Capture APO ("CrossFX microphone", design rev 4 §6.4, plan W12-C) for the elevated helper:
//! pure fail-closed eligibility, path-E registration of at most one due microphone, CAS removal
//! (path E cleanup, the hidden SYSTEM `task-c` verb, remove/unhook/finalize), the write-ahead
//! journal entries for capture endpoints/COM, and plan/status report documents.
//!
//! What of the maker's a microphone carries, and the few Windows switches the user may let CrossFX
//! change, are `crate::settings`' business: path E plans them there, and every removal gives them
//! back there before it takes our own class out.
//!
//! Security rules carried over from the render object: only compiled-in CLSIDs/keys/task paths;
//! no argument names a DLL, path, CLSID or endpoint; capture registration happens **only** on
//! path E (`repair`/explicit `register`), never by the installer, never by task C; removal only
//! ever removes our compiled-in CLSID (compare-and-swap, keeping foreign entries), restores the
//! mode list only when it still equals what we wrote, never writes `Disable_SysFx` or vendor
//! values, and never restarts Audiosrv.

use crossfx_core::apo::{
    CAPTURE_CLSID_LIST_PIDS, CAPTURE_EMPTY_CLSID_LIST_PIDS, CLSID_CAPTURE_APO, MicApo,
    PKEY_CAPTURE_MFX_MODES, PKEY_COMPOSITE_MFX, canonical_endpoint_guid, capture_channels_in_scope,
    capture_mode_list,
};
use crossfx_core::apo_vendor::{PortFacts, former_port, parse_keep};
use serde::Serialize;

use crate::decide::{self, MalformedFx, normalized_list};
use crate::engine::{VERSION, validate_journal};
use crate::offers::{self, MicrophoneOffers};
use crate::settings::{self, Flow, SettingKey};

use crate::os::{
    CaptureEndpointSnapshot, EndpointEntry, EngineState, FxValue, HostFacts, JOURNAL_SCHEMA,
    Journal, JournalRead, Os, OsError, Stage, com_equals_prior, com_matches, com_present,
    desired_capture_com_state,
};

/// How far the boot marker of a capture pending flag may be off, in FILETIME ticks: two minutes,
/// as the app allows for the same fields. The marker is the system clock minus the uptime, so a
/// clock correction (time synchronization, a change by hand) moves it within one boot. The
/// Audiosrv process id has to match as well and tells a quick reboot apart; the finalizer, which
/// has the marker alone, keeps the tight [`boot_marker_matches`](crate::os::boot_marker_matches).
pub const CAPTURE_BOOT_TOLERANCE: u64 = 1_200_000_000;

/// Whether a capture pending-add flag in `EngineState` belongs to the current boot and Audiosrv
/// instance. A stored zero pid/boot is treated as matching (conservative pending); when both are
/// recorded they must match the current instance/boot.
#[must_use]
pub fn capture_restart_pending_active(
    pending: bool,
    stored_audiosrv_pid: u32,
    stored_boot_id: u64,
    current_audiosrv_pid: u32,
    host: &HostFacts,
) -> bool {
    pending
        && (stored_audiosrv_pid == 0 || stored_audiosrv_pid == current_audiosrv_pid)
        && (stored_boot_id == 0
            || stored_boot_id.abs_diff(host.boot_marker) <= CAPTURE_BOOT_TOLERANCE)
}

/// Clear the separate capture pending fields of an existing `EngineState` (never creates it),
/// leaving render `RestartPending` untouched.
pub(crate) fn clear_capture_pending_state<O: Os>(os: &mut O) {
    if let Ok(Some(mut state)) = os.read_state()
        && (state.capture_restart_pending
            || state.capture_audiosrv_pid != 0
            || state.capture_boot_id != 0)
    {
        state.capture_restart_pending = false;
        state.capture_audiosrv_pid = 0;
        state.capture_boot_id = 0;
        let _ = os.write_state(&state);
    }
}

/// Clear a stale or unreferenced capture pending flag from `task-c`: a pending add that still
/// belongs to the current Audiosrv instance and boot and still has a capture registration keeps
/// its flag; a new Audiosrv instance or boot, or no remaining capture reference, clears it.
fn clear_capture_pending_if_stale_or_unreferenced<O: Os>(os: &mut O) {
    let Ok(Some(mut state)) = os.read_state() else {
        return;
    };
    if !state.capture_restart_pending
        && state.capture_audiosrv_pid == 0
        && state.capture_boot_id == 0
    {
        return;
    }
    let aud = os.audiosrv_status().unwrap_or_default();
    let host = os.host_facts().ok();
    let active = host.as_ref().is_some_and(|host| {
        capture_restart_pending_active(
            state.capture_restart_pending,
            state.capture_audiosrv_pid,
            state.capture_boot_id,
            aud.pid,
            host,
        )
    });
    let referenced = any_capture_reference_left(os).unwrap_or(true);
    if !active || !referenced {
        state.capture_restart_pending = false;
        state.capture_audiosrv_pid = 0;
        state.capture_boot_id = 0;
        let _ = os.write_state(&state);
    }
}

/// Write-ahead capture pending: before path E writes `,14` (or the mode list) it records
/// `CaptureRestartPending` with the current Audiosrv pid and boot marker in `EngineState`, so a
/// crash between the list write and the helper's exit still leaves a recoverable pending add.
/// Returns `Some(before)` only when a state write happened; the caller restores `before` when the
/// registration fails or changes nothing.
fn mark_capture_pending_ahead<O: Os>(
    os: &mut O,
    host: &HostFacts,
) -> Result<Option<Option<EngineState>>, OsError> {
    let before = os.read_state()?;
    let aud = os.audiosrv_status().unwrap_or_default();
    let mut state = match before.clone() {
        Some(state) => state,
        None => EngineState::fresh(VERSION, os.now_filetime(), aud.pid, host.boot_marker),
    };
    if state.capture_restart_pending
        && state.capture_audiosrv_pid == aud.pid
        && state.capture_boot_id == host.boot_marker
    {
        return Ok(None);
    }
    state.capture_restart_pending = true;
    state.capture_audiosrv_pid = aud.pid;
    state.capture_boot_id = host.boot_marker;
    os.write_state(&state)?;
    Ok(Some(before))
}

/// Record that a replaced APO DLL still has to be loaded for the microphone: both APOs live in the
/// one DLL, so replacing it for either leaves the old file mapped in the capture graph until
/// Audiosrv or Windows restarts. Without a registered microphone nothing is recorded (`false`).
/// `state` is updated even when the write fails, so the caller's next state write carries it.
///
/// # Errors
/// `EngineState` could not be written.
pub(crate) fn mark_capture_pending_for_replaced_dll<O: Os>(
    os: &mut O,
    host: &HostFacts,
    state: &mut Option<EngineState>,
) -> Result<bool, OsError> {
    if !any_capture_reference_left(os).unwrap_or(true) {
        return Ok(false);
    }
    let aud = os.audiosrv_status().unwrap_or_default();
    let now = os.now_filetime();
    let marked =
        state.get_or_insert_with(|| EngineState::fresh(VERSION, now, aud.pid, host.boot_marker));
    marked.capture_restart_pending = true;
    marked.capture_audiosrv_pid = aud.pid;
    marked.capture_boot_id = host.boot_marker;
    os.write_state(marked)?;
    Ok(true)
}

fn restore_capture_pending_ahead<O: Os>(os: &mut O, before: Option<EngineState>) {
    match before {
        Some(state) => {
            let _ = os.write_state(&state);
        }
        None => {
            let _ = os.delete_state();
        }
    }
}

/// The capture COM key default text.
pub const CAPTURE_CLSID: &str = CLSID_CAPTURE_APO;
const CAPTURE_MODE_DEFAULT: &str = crossfx_core::apo::MODE_DEFAULT;
const CAPTURE_MODE_COMMUNICATIONS: &str = crossfx_core::apo::MODE_COMMUNICATIONS;

/// One capture endpoint's eligibility verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureVerdict {
    /// Eligible, with the planned sole-entry composite and mode list.
    Eligible(CapturePlan),
    /// Fail-closed ineligible with the short reason code.
    Ineligible {
        /// `windows_10`, `arm64`, `not_x64`, `mic_apo_none`, `not_hardware`, `fxsound_endpoint`,
        /// `missing_fx_properties`, `vendor_effects`, `enhancements_off`, `effect_pack`,
        /// `malformed_fx`, `device_format`.
        reason: &'static str,
    },
}

/// Planned capture registration of one eligible microphone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturePlan {
    /// The composite MFX list (`,14`) prior state (`None` = absent/empty).
    pub composite_prior: Option<Vec<String>>,
    /// The sole-entry list `[capture CLSID]`.
    pub composite_planned: Vec<String>,
    /// The current list already holds our capture CLSID alone.
    pub already_listed: bool,
    /// A write of `,14` is needed.
    pub needs_composite_write: bool,
    /// The `{d3993a3f-…},6` mode list prior state (`None` = absent/empty).
    pub modes_prior: Option<Vec<String>>,
    /// The mode list we write (`capture_mode_list(mic_apo)`).
    pub modes_planned: Vec<String>,
    /// A write of `{d3993a3f-…},6` is needed.
    pub needs_modes_write: bool,
}

/// Whether `name` is Windows' own default microphone effect pack (Voice Clarity): the only
/// active pack that does not make a microphone ineligible. Fail closed for any unknown name.
#[must_use]
pub fn is_windows_default_mic_pack(name: &str) -> bool {
    crossfx_core::apo::is_windows_default_mic_pack(name)
}

fn list_is_exact_ours(list: &[String], our_clsid: &str) -> bool {
    // Exactly one entry, our CLSID: duplicates of our own CLSID are malformed/foreign.
    list.len() == 1 && list[0].eq_ignore_ascii_case(our_clsid)
}

/// Explicit security descriptor for the `CrossFX Engine Repair` task: SYSTEM and Administrators
/// full control, the active console user's SID read and execute (`FRFX`). Task Scheduler checks a
/// task's DACL with file rights: `GetTask` needs file read, `IRegisteredTask::Run` file execute;
/// neither lets the user change or delete the task. Validates the SID shape (no injection into the
/// SDDL/XML).
///
/// # Errors
/// `console_sid` is not a bare `S-1-…` SID string.
pub fn engine_repair_task_sddl(console_sid: &str) -> Result<String, OsError> {
    if !valid_sid(console_sid) {
        return Err(OsError::new("engine repair task sid", 87));
    }
    Ok(format!(
        "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FRFX;;;{console_sid})"
    ))
}

fn valid_sid(sid: &str) -> bool {
    let mut parts = sid.split('-');
    parts.next() == Some("S")
        && parts.next() == Some("1")
        && parts.clone().count() >= 2
        && parts.all(|part| {
            !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) && part.len() <= 10
        })
}

pub(crate) fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

/// The XML definition of the SYSTEM scheduled task `CrossFX Engine Repair` (fixed compiled helper
/// path, fixed hidden verb `task-c`, no user-controlled parameters): logon trigger, one-minute
/// repetition trigger and on-demand run; `IgnoreNew`; 2-minute execution limit; highest run level;
/// SYSTEM principal; hidden; no network/idle requirement.
///
/// # Errors
/// The executable path is empty or the console SID is invalid.
pub fn engine_repair_task_xml(exe: &str, console_sid: &str) -> Result<String, OsError> {
    if exe.is_empty()
        || exe
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '\r' | '\n'))
        || !valid_sid(console_sid)
    {
        return Err(OsError::new("engine repair task xml", 87));
    }
    let exe = xml_escape(exe);
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.4" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>CrossFX</Author>
    <Description>Removes CrossFX microphone effect registrations that are no longer due.</Description>
  </RegistrationInfo>
  <Triggers>
    <TimeTrigger>
      <Repetition>
        <Interval>PT1M</Interval>
        <StopAtDurationEnd>false</StopAtDurationEnd>
      </Repetition>
      <StartBoundary>2020-01-01T00:00:00</StartBoundary>
      <Enabled>true</Enabled>
    </TimeTrigger>
    <LogonTrigger>
      <Repetition>
        <Interval>PT1M</Interval>
        <StopAtDurationEnd>false</StopAtDurationEnd>
      </Repetition>
      <Enabled>true</Enabled>
    </LogonTrigger>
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
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>true</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT2M</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>task-c</Arguments>
    </Exec>
  </Actions>
</Task>"#
    ))
}

/// Canonical bare braced endpoint GUID for a due record value (full WASAPI endpoint id or bare
/// GUID). `None` for empty or invalid text.
fn canonical_due(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    canonical_endpoint_guid(trimmed)
}

/// Validate a capture mode list: absent/empty or exactly what we would write (all entries valid
/// GUIDs, containing DEFAULT).
#[must_use]
pub fn capture_modes_well_formed(value: &FxValue<Vec<String>>) -> bool {
    match normalized_list(value) {
        Ok(None) => true,
        Ok(Some(list)) => list
            .iter()
            .any(|mode| mode.eq_ignore_ascii_case(CAPTURE_MODE_DEFAULT)),
        Err(MalformedFx) => false,
    }
}

/// Pure capture eligibility (fail closed): Windows 11 x64 (`mic_apo != None`), hardware PnP
/// devnode not FxSound virtual/combined Bluetooth, `FxProperties` present, every
/// `{d04e05a6…}` capture CLSID list among PIDs 1, 2, 5..=20 absent/empty (`,14` may hold only our
/// capture CLSID for an idempotent re-register), `Disable_SysFx` not 1, effect pack absent/inactive
/// or Windows' default microphone pack (Voice Clarity), device format ≤ 2 channels, mode list
/// absent/well-formed.
#[must_use]
pub fn evaluate_capture(
    ep: &CaptureEndpointSnapshot,
    host: &HostFacts,
    mic_apo: MicApo,
) -> CaptureVerdict {
    use crate::os::NativeArch;
    if !decide::is_windows_11(host.windows_build) {
        return CaptureVerdict::Ineligible {
            reason: "windows_10",
        };
    }
    if host.native_arch == NativeArch::Arm64 {
        return CaptureVerdict::Ineligible { reason: "arm64" };
    }
    if host.native_arch != NativeArch::X64 {
        return CaptureVerdict::Ineligible { reason: "not_x64" };
    }
    if mic_apo == MicApo::None {
        return CaptureVerdict::Ineligible {
            reason: "mic_apo_none",
        };
    }
    if !decide::on_hardware_bus(&ep.enumerator) || !ep.devnode_working {
        return CaptureVerdict::Ineligible {
            reason: "not_hardware",
        };
    }
    let classifier = fxvad_facts(ep);
    if crossfx_core::fxvad::classify(&classifier).is_some() {
        return CaptureVerdict::Ineligible {
            reason: "fxsound_endpoint",
        };
    }
    if ep.combined_bluetooth {
        return CaptureVerdict::Ineligible {
            reason: "not_hardware",
        };
    }

    if !ep.has_fx_properties {
        return CaptureVerdict::Ineligible {
            reason: "missing_fx_properties",
        };
    }
    // Every capture CLSID list among PIDs 1, 2, 5..=20 absent/empty; `,14` may hold only ours.
    // Entries are trimmed and validated the same way as the engine does (parity).
    for pid in CAPTURE_CLSID_LIST_PIDS {
        let Some(value) = ep.clsid_lists.get(&pid) else {
            continue;
        };
        match normalized_list(value) {
            Ok(None) => {}
            Err(MalformedFx) => {
                return CaptureVerdict::Ineligible {
                    reason: "vendor_effects",
                };
            }
            Ok(Some(list)) => {
                if pid == 14 && list_is_exact_ours(&list, CAPTURE_CLSID) {
                    continue;
                }
                return CaptureVerdict::Ineligible {
                    reason: "vendor_effects",
                };
            }
        }
    }
    // Explicit composite_mfx consistency (some callers fill only the dedicated field).
    match normalized_list(&ep.composite_mfx) {
        Err(MalformedFx) => {
            return CaptureVerdict::Ineligible {
                reason: "vendor_effects",
            };
        }
        Ok(Some(list)) if !list_is_exact_ours(&list, CAPTURE_CLSID) => {
            return CaptureVerdict::Ineligible {
                reason: "vendor_effects",
            };
        }
        _ => {}
    }
    if !CAPTURE_EMPTY_CLSID_LIST_PIDS.iter().all(|&pid| {
        matches!(
            ep.clsid_lists.get(&pid).map(normalized_list),
            None | Some(Ok(None))
        )
    }) {
        return CaptureVerdict::Ineligible {
            reason: "vendor_effects",
        };
    }
    match ep.disable_sysfx {
        FxValue::Malformed => {
            return CaptureVerdict::Ineligible {
                reason: "malformed_fx",
            };
        }
        FxValue::Present(1) => {
            return CaptureVerdict::Ineligible {
                reason: "enhancements_off",
            };
        }
        FxValue::Absent | FxValue::Present(_) => {}
    }
    // Effect pack, fail closed: Enabled=1 is judged independently of the name (no name, a broken
    // name or an unknown/vendor name is not the default pack); an inactive pack is allowed, but a
    // malformed name/state fails closed. `read_capture_endpoint` also reads the real Windows
    // association value into the name when `,27` is absent.
    match (&ep.effect_pack_active, &ep.effect_pack_name) {
        (FxValue::Malformed, _) | (_, FxValue::Malformed) => {
            return CaptureVerdict::Ineligible {
                reason: "effect_pack",
            };
        }
        // No pack at all, or an explicitly disabled pack (Enabled=0), is inactive.
        (FxValue::Absent, FxValue::Absent) | (FxValue::Present(false), _) => {}
        // Enabled=1 (or a name without an explicit Enabled=0: win.rs/audio read an absent Enabled
        // as active) is active and fails closed unless it is the exact default pack allowlist.
        (FxValue::Absent | FxValue::Present(true), FxValue::Present(name)) => {
            if !is_windows_default_mic_pack(name) {
                return CaptureVerdict::Ineligible {
                    reason: "effect_pack",
                };
            }
        }
        (FxValue::Present(true), FxValue::Absent) => {
            return CaptureVerdict::Ineligible {
                reason: "effect_pack",
            };
        }
    }
    match ep.format_channels {
        FxValue::Malformed | FxValue::Absent => {
            return CaptureVerdict::Ineligible {
                reason: "device_format",
            };
        }
        FxValue::Present(ch) if !capture_channels_in_scope(ch) => {
            return CaptureVerdict::Ineligible {
                reason: "device_format",
            };
        }
        FxValue::Present(_) => {}
    }
    if !capture_modes_well_formed(&ep.capture_modes) {
        return CaptureVerdict::Ineligible {
            reason: "malformed_fx",
        };
    }
    let composite_from_dedicated = normalized_list(&ep.composite_mfx).ok().flatten();
    let composite_from_lists = ep
        .clsid_lists
        .get(&14)
        .and_then(|value| normalized_list(value).ok().flatten());
    let current_composite = composite_from_dedicated.or(composite_from_lists);
    let already_listed = current_composite
        .as_ref()
        .is_some_and(|list| list.iter().any(|e| e.eq_ignore_ascii_case(CAPTURE_CLSID)));
    let composite_prior = if already_listed {
        None
    } else {
        current_composite
    };
    let composite_planned = vec![CAPTURE_CLSID.to_owned()];
    let needs_composite_write = !already_listed;
    let modes_prior = normalized_list(&ep.capture_modes).ok().flatten();
    let modes_planned = capture_mode_list(mic_apo);
    let needs_modes_write = modes_prior.as_ref() != Some(&modes_planned);
    // A mode list already matching only DEFAULT for CommunicationsOnly? always write our exact list
    // when it differs; an existing list that already contains DEFAULT and matches is left alone.
    CaptureVerdict::Eligible(CapturePlan {
        composite_prior,
        composite_planned,
        already_listed,
        needs_composite_write,
        modes_prior,
        modes_planned,
        needs_modes_write,
    })
}

fn fxvad_facts(ep: &CaptureEndpointSnapshot) -> crossfx_core::fxvad::DeviceFacts<'_> {
    crossfx_core::fxvad::DeviceFacts {
        service: ep.service.as_deref(),
        hardware_ids: &ep.hardware_ids,
        compatible_ids: &ep.compatible_ids,
        friendly_name: &ep.friendly_name,
        adapter_name: &ep.adapter_name,
        on_hardware_bus: decide::on_hardware_bus(&ep.enumerator),
    }
}

/// Whether a capture endpoint lists our capture CLSID in its composite MFX list (`,14`).
#[must_use]
pub fn capture_endpoint_listed(ep: &CaptureEndpointSnapshot) -> bool {
    let dedicated = normalized_list(&ep.composite_mfx)
        .ok()
        .flatten()
        .is_some_and(|list| list.iter().any(|e| e.eq_ignore_ascii_case(CAPTURE_CLSID)));
    let list14 = ep
        .clsid_lists
        .get(&14)
        .and_then(|value| normalized_list(value).ok().flatten())
        .is_some_and(|list| list.iter().any(|e| e.eq_ignore_ascii_case(CAPTURE_CLSID)));
    dedicated || list14
}

/// Whether any capture endpoint lists our capture CLSID.
#[must_use]
pub fn any_capture_listed(endpoints: &[CaptureEndpointSnapshot]) -> bool {
    endpoints.iter().any(capture_endpoint_listed)
}

/// Find the capture journal entry for `guid` (flow `capture`).
fn capture_entry<'a>(journal: &'a Journal, guid: &str) -> Option<&'a EndpointEntry> {
    journal
        .endpoints
        .iter()
        .find(|e| e.flow == "capture" && e.guid.eq_ignore_ascii_case(guid))
}

fn write_capture_journal<O: Os>(os: &mut O, journal: &Journal) -> Result<(), OsError> {
    if !validate_journal(journal) {
        return Err(OsError::new("capture journal validate", 13));
    }
    os.write_journal(journal)
}

fn new_journal(run_id: &str, dll_path: &str) -> Journal {
    Journal {
        schema: JOURNAL_SCHEMA,
        version: VERSION.to_owned(),
        run_id: run_id.to_owned(),
        stage: Stage::Done,
        dll_path: dll_path.to_owned(),
        capture_com_written: false,
        capture_com_prior: None,
        capture_com_changed_by_run: None,
        com_written: false,
        com_prior: None,
        com_changed_by_run: None,
        com_added_by: None,
        engine_state_created_by: None,
        journal_created_by: run_id.to_owned(),
        endpoints: Vec::new(),
    }
}

fn load_capture_journal<O: Os>(os: &mut O) -> Option<Journal> {
    match os.read_journal() {
        Ok(JournalRead::Present(journal)) if validate_journal(&journal) => Some(journal),
        Ok(JournalRead::Absent) => None,
        _ => None,
    }
}

fn capture_entry_from_plan(
    guid: &str,
    plan: &CapturePlan,
    fresh: &CaptureEndpointSnapshot,
    existing: Option<&EndpointEntry>,
    run_id: &str,
) -> EndpointEntry {
    if let Some(old) = existing {
        let mut entry = old.clone();
        entry.flow = "capture".to_owned();
        entry.guid = guid.to_owned();
        entry.composite_key = PKEY_COMPOSITE_MFX.to_owned();
        entry.modes_key = PKEY_CAPTURE_MFX_MODES.to_owned();
        if plan.needs_composite_write && plan.already_listed {
            entry.composite_written = plan.composite_planned.clone();
        }
        if plan.needs_composite_write && !plan.already_listed {
            entry.composite_prior = plan.composite_prior.clone();
            entry.composite_written = plan.composite_planned.clone();
            entry.added_by = run_id.to_owned();
        }
        if plan.needs_modes_write {
            if entry.modes_written.is_none() {
                entry.modes_prior = plan.modes_prior.clone();
            }
            entry.modes_written = Some(plan.modes_planned.clone());
        }
        if !fresh.context_key_present {
            entry.context_prior_existed = false;
        }
        entry
    } else if plan.already_listed {
        EndpointEntry {
            flow: "capture".to_owned(),
            guid: guid.to_owned(),
            composite_key: PKEY_COMPOSITE_MFX.to_owned(),
            composite_prior: plan.composite_prior.clone(),
            composite_written: plan.composite_planned.clone(),
            modes_key: PKEY_CAPTURE_MFX_MODES.to_owned(),
            modes_prior: plan.modes_prior.clone(),
            modes_written: if plan.needs_modes_write {
                Some(plan.modes_planned.clone())
            } else {
                None
            },
            context_created: false,
            context_prior_existed: fresh.context_key_present,
            added_by: run_id.to_owned(),
        }
    } else {
        EndpointEntry {
            flow: "capture".to_owned(),
            guid: guid.to_owned(),
            composite_key: PKEY_COMPOSITE_MFX.to_owned(),
            composite_prior: plan.composite_prior.clone(),
            composite_written: plan.composite_planned.clone(),
            modes_key: PKEY_CAPTURE_MFX_MODES.to_owned(),
            modes_prior: plan.modes_prior.clone(),
            modes_written: plan.needs_modes_write.then(|| plan.modes_planned.clone()),
            context_created: !fresh.context_key_present,
            context_prior_existed: fresh.context_key_present,
            added_by: run_id.to_owned(),
        }
    }
}

/// Remove our capture CLSID from one capture endpoint by compare-and-swap. Never adds; removes
/// only our compiled-in CLSID; keeps foreign entries; restores the mode list from `entry` only
/// when the current list still equals what the journal recorded; deletes the mode list only if we
/// created it and it is still ours (prior absent); leaves another program's changes alone.
/// Returns whether anything changed.
///
/// The values of others that CrossFX changed on the user's word go back first
/// ([`settings::restore`]); what follows is the ordinary removal, which then has nothing left to
/// do in those lists.
///
/// # Errors
/// A read or write failed (fail closed; caller reports it).
pub fn cas_remove_capture_endpoint<O: Os>(
    os: &mut O,
    guid: &str,
    entry: Option<&EndpointEntry>,
    restore_modes: bool,
) -> Result<bool, OsError> {
    if !decide::is_braced_guid(guid) {
        return Err(OsError::new("capture guid", 87));
    }
    let mut found = os.read_capture_endpoint(guid)?;
    let mut changed = settings::restore(os, Flow::Capture, guid, found.is_none())?;
    if changed {
        found = os.read_capture_endpoint(guid)?;
    }
    let Some(ep) = found else {
        return Ok(changed);
    };
    let current = match normalized_list(&ep.composite_mfx) {
        Ok(list) => list,
        Err(MalformedFx) => {
            return Err(OsError::new("capture composite malformed", 13));
        }
    };
    if let Some(list) = current
        && list.iter().any(|e| e.eq_ignore_ascii_case(CAPTURE_CLSID))
    {
        let filtered: Vec<String> = list
            .into_iter()
            .filter(|e| !e.eq_ignore_ascii_case(CAPTURE_CLSID))
            .collect();
        if filtered.is_empty() {
            os.delete_capture_mfx(guid)?;
        } else {
            os.set_capture_mfx(guid, &filtered)?;
        }
        changed = true;
    }
    // Verify our CLSID is gone after the write.
    if let Some(after) = os.read_capture_endpoint(guid)?
        && matches!(
            normalized_list(&after.composite_mfx),
            Ok(Some(list)) if list.iter().any(|e| e.eq_ignore_ascii_case(CAPTURE_CLSID))
        )
    {
        return Err(OsError::new("capture composite residue", 13));
    }
    if restore_modes
        && let Some(entry) = entry
        && let Some(written) = &entry.modes_written
    {
        let current_modes = normalized_list(&ep.capture_modes).ok().flatten();
        if current_modes.as_ref() == Some(written) {
            match &entry.modes_prior {
                Some(prior) => os.set_capture_modes(guid, prior)?,
                None => os.delete_capture_modes(guid)?,
            }
            changed = true;
        }
    }
    // Delete our context key when this endpoint no longer lists our CLSID and we created the key
    // (or the journal is unavailable, bounded recovery: our context GUID tree with no capture
    // registration left is safe to remove).
    let delete_context = entry.is_some_and(|entry| entry.context_created) || entry.is_none();
    if delete_context {
        let after = os.read_capture_endpoint(guid)?;
        let still_listed = after.as_ref().is_some_and(capture_endpoint_listed);
        if !still_listed && after.as_ref().is_some_and(|e| e.context_key_present) {
            os.delete_capture_context_keys(guid)?;
            changed = true;
        }
    }
    Ok(changed)
}

/// The microphones a run leaves registered: the due one, those the app says are only unplugged
/// (`mic_apo_keep`, item «absent is not given up»), and the due one's own former port while the
/// new port is not registered. The app cannot be relied on for the last: it lists nothing for a
/// microphone the user picked by hand, and an app of 1.2.x writes no list at all. Taking the former
/// port out would lose the choices that `--microphone-previous-port` is there to take over, before
/// anything is set up in the new one. Once the new port is registered there is no former port any
/// more, and the next task C takes the old registration out.
///
/// Nothing due: none, whatever the list says.
fn kept_microphones<O: Os>(os: &mut O, due: Option<&str>) -> Vec<String> {
    let Some(due) = due else {
        return Vec::new();
    };
    let mut keep = vec![due.to_owned()];
    keep.extend(
        os.read_mic_apo_keep()
            .map(|text| parse_keep(&text))
            .unwrap_or_default(),
    );
    if let Ok(endpoints) = os.list_capture_endpoints() {
        let facts: Vec<PortFacts<'_>> = endpoints.iter().map(port_facts).collect();
        if let Some(former) = former_port(due, &facts)
            && !keep.iter().any(|known| known.eq_ignore_ascii_case(former))
        {
            keep.push(former.to_owned());
        }
    }
    keep
}

fn remove_capture_entries_except<O: Os>(
    os: &mut O,
    journal: &mut Option<Journal>,
    keep: &[String],
    restore_modes: bool,
) -> Result<(bool, usize), OsError> {
    let kept = |guid: &str| keep.iter().any(|known| known.eq_ignore_ascii_case(guid));
    let mut changed = false;
    let mut failed = 0_usize;
    let mut failed_guids: Vec<String> = Vec::new();
    let mut succeeded_guids: Vec<String> = Vec::new();
    // Journal entries first (CAS with prior/modes restore).
    if let Some(j) = journal.as_mut() {
        let entries: Vec<EndpointEntry> = j
            .endpoints
            .iter()
            .filter(|e| e.flow == "capture")
            .cloned()
            .collect();
        for entry in entries {
            if kept(&entry.guid) {
                continue;
            }
            match cas_remove_capture_endpoint(os, &entry.guid, Some(&entry), restore_modes) {
                Ok(c) => {
                    changed |= c;
                    succeeded_guids.push(entry.guid.clone());
                    j.endpoints.retain(|e| {
                        !(e.flow == "capture" && e.guid.eq_ignore_ascii_case(&entry.guid))
                    });
                }
                Err(_) => {
                    failed += 1;
                    failed_guids.push(entry.guid.clone());
                }
            }
        }
    }
    // Bounded rescan of every capture endpoint: remove only our CLSID when the journal did not
    // cover it (or the journal is absent/tampered). Entries already handled above are not
    // counted twice; a failed journal attempt stays failed and keeps its journal record. A list
    // read error is a failure too (never silently "no residue").
    let endpoints = os.list_capture_endpoints()?;
    for ep in endpoints {
        if kept(&ep.guid) {
            // Never remove the due microphone's registration in task C; it never adds either.
            continue;
        }
        if succeeded_guids
            .iter()
            .any(|g| g.eq_ignore_ascii_case(&ep.guid))
            || failed_guids
                .iter()
                .any(|g| g.eq_ignore_ascii_case(&ep.guid))
        {
            continue;
        }
        let entry_owned = journal
            .as_ref()
            .and_then(|j| capture_entry(j, &ep.guid))
            .cloned();
        // Even without our CLSID in the list, a leftover context key is cleaned below by
        // cas_remove_capture_endpoint (it reads the endpoint afresh).
        if !capture_endpoint_listed(&ep) && !ep.context_key_present {
            continue;
        }
        match cas_remove_capture_endpoint(os, &ep.guid, entry_owned.as_ref(), restore_modes) {
            Ok(c) => {
                changed |= c;
                succeeded_guids.push(ep.guid.clone());
                if let Some(j) = journal.as_mut() {
                    j.endpoints.retain(|e| {
                        !(e.flow == "capture" && e.guid.eq_ignore_ascii_case(&ep.guid))
                    });
                }
            }
            Err(_) => {
                failed += 1;
                failed_guids.push(ep.guid.clone());
            }
        }
    }
    // Endpoints known only to the settings record (their journal entry is gone, or Windows forgot
    // the endpoint).
    for guid in settings::recorded(os, Flow::Capture) {
        if kept(&guid) || failed_guids.iter().any(|g| g.eq_ignore_ascii_case(&guid)) {
            continue;
        }
        match cas_remove_capture_endpoint(os, &guid, None, false) {
            Ok(c) => changed |= c,
            Err(_) => {
                failed += 1;
                failed_guids.push(guid);
            }
        }
    }
    // Drop capture journal entries not kept, except those whose removal failed (the journal is
    // preserved so a retry knows their prior values).
    if let Some(j) = journal.as_mut() {
        j.endpoints.retain(|e| {
            e.flow != "capture"
                || kept(&e.guid)
                || failed_guids.iter().any(|g| g.eq_ignore_ascii_case(&e.guid))
        });
    }
    Ok((changed, failed))
}

fn any_capture_reference_left<O: Os>(os: &mut O) -> Result<bool, OsError> {
    if let Ok(endpoints) = os.list_capture_endpoints() {
        if any_capture_listed(&endpoints) {
            return Ok(true);
        }
    } else {
        return Ok(true);
    }
    if let Ok(JournalRead::Present(journal)) = os.read_journal()
        && journal.endpoints.iter().any(|e| {
            e.flow == "capture"
                && matches!(
                    os.read_capture_endpoint(&e.guid),
                    Ok(Some(ref ep)) if capture_endpoint_listed(ep)
                )
        })
    {
        return Ok(true);
    }
    Ok(false)
}

fn cleanup_capture_com_if_unreferenced<O: Os>(
    os: &mut O,
    journal: &mut Option<Journal>,
    delete_task: bool,
) -> Result<bool, OsError> {
    if any_capture_reference_left(os)? {
        return Ok(false);
    }
    let mut changed = false;
    let com = os.read_capture_com_state()?;
    if com_present(&com) {
        os.remove_capture_com()?;
        changed = true;
    }
    if let Some(j) = journal.as_mut()
        && (j.capture_com_written
            || j.capture_com_prior.is_some()
            || j.capture_com_changed_by_run.is_some())
    {
        j.capture_com_written = false;
        j.capture_com_prior = None;
        j.capture_com_changed_by_run = None;
    }
    if delete_task && os.delete_engine_repair_task()? {
        changed = true;
    }
    Ok(changed)
}

/// Whether a set-up microphone that is ineligible for `reason` is the user's to decide about: the
/// maker's effects and switched-off enhancements can both be agreed to in the effect's options, and
/// the app keeps such a microphone in `mic_apo_due` for that. It is given up by a due record that
/// no longer names it and by a removal, never by a run that was not asked about it.
fn for_the_user_to_decide(reason: &str) -> bool {
    matches!(reason, "vendor_effects" | "enhancements_off")
}

/// One capture sync report (for logging and tests).
#[derive(Debug, Clone, Default)]
pub struct CaptureReport {
    /// Something changed.
    pub changed: bool,
    /// Failures (exit Failed when > 0).
    pub failed: bool,
    /// A capture endpoint is registered (due and eligible) after the run.
    pub registered: bool,
    /// A capture registration/list write needs an Audiosrv restart to load.
    pub needs_restart: bool,
    /// Short log lines.
    pub lines: Vec<String>,
}

/// Path E capture sync (after the render path-E flow): called by `repair` and explicit `register`.
/// With `mic_apo == None` only removes any stale capture registration. Otherwise registers the
/// single console-due microphone if eligible, and CAS-removes any capture registration named
/// neither by the due record nor by the list of microphones that are only unplugged. Capture COM is
/// written only here, never by `register --from-installer`; task C is installed when a capture
/// endpoint is registered.
///
/// `request` is what the command line asks for about the due microphone beyond the registration
/// itself; an empty one keeps the choices of earlier runs. A request that cannot be met fails the
/// run and leaves a registered microphone as it is.
/// Without one, a registered microphone that has only become ineligible for something the user can
/// decide about ([`for_the_user_to_decide`]) stays as it is too.
#[allow(clippy::too_many_lines)]
pub fn path_e<O: Os>(
    os: &mut O,
    host: &HostFacts,
    dll_path: &str,
    options_run_id: Option<&str>,
    mic_apo: MicApo,
    request: &settings::Request,
) -> CaptureReport {
    let mut out = CaptureReport::default();
    let run_id = options_run_id
        .map(str::to_owned)
        .unwrap_or_else(|| os.new_run_id());
    let existed_journal = matches!(os.read_journal(), Ok(JournalRead::Present(_)));
    let mut journal = load_capture_journal(os);
    let before_journal = journal.clone();
    let due_raw = os.read_mic_apo_due();
    // Tri-state due: absent/unreadable (`None`) is no change for path E (old records and a
    // failed console-hive read must not wipe a working capture registration); the empty string
    // is an explicit "not due" (remove all); a GUID registers only that microphone.
    let due = match (mic_apo, due_raw.as_deref()) {
        (MicApo::None, _) => None,
        (_, None) => {
            out.lines
                .push("capture: mic_apo_due absent or unreadable; capture unchanged".to_owned());
            // The registration, if any, stays: the caller must not drop its pending marker.
            out.registered = any_capture_reference_left(os).unwrap_or(true);
            return out;
        }
        (_, Some(text)) if text.trim().is_empty() => None,
        (_, Some(text)) => match canonical_due(text) {
            Some(guid) => Some(guid),
            None => {
                out.lines.push(format!(
                    "capture: microphone id {:?} is not a valid endpoint id; removing ours",
                    text.trim()
                ));
                None
            }
        },
    };
    let mut failed = false;
    let mut removed_any = false;
    let mut ahead_prior: Option<Option<EngineState>> = None;
    // Remove capture registrations not named by the due record (or all when none due).
    let keep = kept_microphones(os, due.as_deref());
    match remove_capture_entries_except(os, &mut journal, &keep, true) {
        Ok((changed, fails)) => {
            out.changed |= changed;
            removed_any |= changed;
            if fails > 0 {
                failed = true;
                out.lines.push(format!(
                    "capture: {} endpoint(s) could not be unhooked",
                    fails
                ));
            }
        }
        Err(_) => {
            failed = true;
            out.lines.push("capture: cleanup read failed".to_owned());
        }
    }
    let mut registered_guid: Option<String> = None;
    let mut was_listed = false;
    if let Some(due_guid) = due.as_deref() {
        {
            match os.read_capture_endpoint(due_guid) {
                // keep block structure below
                Ok(Some(ep)) => {
                    match judge_due(os, &ep, host, mic_apo, request, journal.as_ref()) {
                        Err(error) => {
                            // What was changed on this microphone, or what is there, is unknown:
                            // nothing of it is touched.
                            failed = true;
                            if capture_endpoint_listed(&ep) {
                                registered_guid = Some(due_guid.to_owned());
                            }
                            out.lines.push(format!(
                                "capture: the settings of {due_guid} could not be planned: {error}"
                            ));
                        }
                        Ok((CaptureVerdict::Ineligible { reason }, _)) if !request.is_empty() => {
                            failed = true;
                            if capture_endpoint_listed(&ep) {
                                registered_guid = Some(due_guid.to_owned());
                            }
                            out.lines.push(format!(
                            "capture: microphone {due_guid} cannot be set up as asked ({reason}); it stays as it was"
                        ));
                        }
                        Ok((CaptureVerdict::Ineligible { reason }, _))
                            if capture_endpoint_listed(&ep)
                                && (!ep.present || for_the_user_to_decide(reason)) =>
                        {
                            // Unplugged says nothing about the microphone: it stays set up for
                            // when it is plugged in again. And this run was not asked about it (a
                            // repair of the output comes here too): taking its set-up away would
                            // cost the user every choice agreed to for it.
                            registered_guid = Some(due_guid.to_owned());
                            was_listed = true;
                            let why = if ep.present {
                                "cannot be set up again as it is"
                            } else {
                                "is not connected"
                            };
                            out.lines.push(format!(
                                "capture: due microphone {due_guid} {why} ({reason}); it stays as it was"
                            ));
                        }
                        Ok((CaptureVerdict::Ineligible { reason }, _)) => {
                            out.lines.push(format!(
                                "capture: due microphone {due_guid} skipped ({reason})"
                            ));
                            if capture_endpoint_listed(&ep) {
                                let existing = journal
                                    .as_ref()
                                    .and_then(|j| capture_entry(j, due_guid))
                                    .cloned();
                                match cas_remove_capture_endpoint(
                                    os,
                                    due_guid,
                                    existing.as_ref(),
                                    true,
                                ) {
                                    Ok(changed) => {
                                        out.changed |= changed;
                                        removed_any |= changed;
                                        if let Some(j) = journal.as_mut() {
                                            j.endpoints.retain(|e| {
                                                !(e.flow == "capture"
                                                    && e.guid.eq_ignore_ascii_case(due_guid))
                                            });
                                        }
                                    }
                                    Err(error) => {
                                        failed = true;
                                        out.lines.push(format!(
                                        "capture: removing ineligible microphone failed: {error}"
                                    ));
                                    }
                                }
                            }
                        }
                        Ok((CaptureVerdict::Eligible(plan), chosen)) => {
                            was_listed = capture_endpoint_listed(&ep);
                            let existing = journal
                                .as_ref()
                                .and_then(|j| capture_entry(j, due_guid))
                                .cloned();
                            let mut blocked = false;
                            let rebuild =
                                chosen.as_ref().is_some_and(settings::Plan::needs_restart);
                            // A switch Windows reads when a program opens the microphone: nothing has
                            // to be loaded again for it alone.
                            let switch_only = was_listed
                                && chosen.is_some()
                                && !rebuild
                                && ep.context_key_present
                                && os.read_capture_com_state().is_ok_and(|com| {
                                    com_matches(&com, &desired_capture_com_state(dll_path))
                                });
                            if plan.needs_composite_write || plan.needs_modes_write || rebuild {
                                match mark_capture_pending_ahead(os, host) {
                                    Ok(written) => {
                                        if let Some(before) = written {
                                            ahead_prior = Some(before);
                                        }
                                    }
                                    Err(error) => {
                                        failed = true;
                                        blocked = true;
                                        out.lines.push(format!(
                                        "capture: writing the capture pending state failed: {error}"
                                    ));
                                    }
                                }
                            }
                            if !blocked {
                                let result = register_capture_endpoint(
                                    os,
                                    &ep,
                                    &plan,
                                    &mut journal,
                                    &run_id,
                                    dll_path,
                                    host,
                                    existed_journal,
                                    existing.as_ref(),
                                    chosen.as_ref(),
                                );
                                match result {
                                    Ok(changed) => {
                                        if !changed && let Some(before) = ahead_prior.take() {
                                            restore_capture_pending_ahead(os, before);
                                        }
                                        out.changed |= changed;
                                        if changed && !switch_only {
                                            out.needs_restart = true;
                                        }
                                        registered_guid = Some(due_guid.to_owned());
                                    }
                                    Err(error) => {
                                        failed = true;
                                        // A microphone registered before this run still is: only
                                        // this run's writes were taken back.
                                        if was_listed {
                                            registered_guid = Some(due_guid.to_owned());
                                        }
                                        if let Some(before) = ahead_prior.take() {
                                            restore_capture_pending_ahead(os, before);
                                        }
                                        out.lines.push(format!(
                                            "capture: registering {due_guid} failed: {error}"
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
                Ok(None) => {
                    out.lines
                        .push(format!("capture: due microphone {due_guid} is not present"));
                }
                Err(error) => {
                    failed = true;
                    out.lines
                        .push(format!("capture: reading {due_guid} failed: {error}"));
                }
            }
        }
    }
    // When nothing is registered keep no capture COM/context/task (references decide, not a
    // removed_any flag: an orphan after a failed removal/rescan is cleaned too); when registered
    // install task C, and roll a new registration back if the task cannot be installed (a
    // registration without its SYSTEM removal task would otherwise leave dead capture state). One
    // that was there before this run stays: a passing Task Scheduler failure in a repair must not
    // cost the user a working microphone effect.
    let _ = removed_any;
    if registered_guid.is_none() {
        if let Err(error) = cleanup_capture_com_if_unreferenced(os, &mut journal, true) {
            failed = true;
            out.lines.push(format!("capture: cleanup failed: {error}"));
        }
    } else if let Err(error) =
        os.install_engine_repair_task(&host.console_user_sid.clone().unwrap_or_default())
    {
        failed = true;
        out.lines.push(format!(
            "capture: installing the repair task failed: {error}"
        ));
        if !was_listed {
            // Roll back this run's new capture registration/context/COM and the pending marker; a
            // microphone kept from earlier runs stays.
            let others: Vec<String> = keep
                .iter()
                .filter(|guid| Some(guid.as_str()) != due.as_deref())
                .cloned()
                .collect();
            if let Err(rollback_error) =
                remove_capture_entries_except(os, &mut journal, &others, true)
            {
                out.lines.push(format!(
                    "capture: rolling back after task install failure failed: {rollback_error}"
                ));
            }
            let _ = cleanup_capture_com_if_unreferenced(os, &mut journal, true);
            if let Some(before) = ahead_prior.take() {
                restore_capture_pending_ahead(os, before);
            }
            registered_guid = None;
            out.needs_restart = false;
        }
    }
    out.registered = registered_guid.is_some()
        || (keep.len() > 1 && any_capture_reference_left(os).unwrap_or(true));
    // Persist the capture journal entries only when this run changed capture state; an idempotent
    // path-E run must not rewrite the journal (render idempotency contract).
    let journal_changed = journal != before_journal;
    if journal_changed {
        if let Some(j) = journal.as_mut()
            && j.stage != Stage::Registering
            && j.stage != Stage::Repairing
        {
            j.stage = Stage::Done;
        }
        if let Some(j) = journal.as_ref()
            && let Err(error) = write_capture_journal(os, j)
        {
            failed = true;
            out.lines
                .push(format!("capture: journal write failed: {error}"));
        }
    }
    let _ = existed_journal;
    if registered_guid.is_some() {
        out.lines.push(format!(
            "capture: registered microphone {} (mode list {})",
            registered_guid.as_deref().unwrap_or(""),
            match registered_guid
                .as_deref()
                .map(|guid| os.read_capture_endpoint(guid))
            {
                Some(Ok(Some(ep))) => normalized_list(&ep.capture_modes)
                    .ok()
                    .flatten()
                    .unwrap_or_default(),
                _ => capture_mode_list(mic_apo),
            }
            .join(";")
        ));
    }
    if out.changed || registered_guid.is_some() || failed {
        // wake task C so a removed non-due microphone is cleaned without waiting for the tick
        let _ = os.wake_engine_repair_task();
    }
    out.failed = failed;
    out
}

/// The due microphone's verdict with the user's choices, stored and asked for now, and the plan of
/// the values to change for them. Without any choice this is [`evaluate_capture`] alone, and the
/// registration writes what it always wrote.
///
/// # Errors
/// The record of earlier changes is needed and cannot be used, or a read failed.
pub(crate) fn judge_due<O: Os>(
    os: &mut O,
    ep: &CaptureEndpointSnapshot,
    host: &HostFacts,
    mic_apo: MicApo,
    request: &settings::Request,
    journal: Option<&Journal>,
) -> Result<(CaptureVerdict, Option<settings::Plan>), OsError> {
    let ordinary = evaluate_capture(ep, host, mic_apo);
    let existing = journal.and_then(|journal| capture_entry(journal, &ep.guid));
    // The journal keeps a list as strings. Where that would not bring back what is there now, the
    // record keeps the bytes, whether or not the user chose anything.
    let inexact = match &ordinary {
        CaptureVerdict::Eligible(plan) => journal_would_lose(os, &ep.guid, plan, existing)?,
        CaptureVerdict::Ineligible { .. } => false,
    };
    let record = match settings::load(os) {
        Ok(record) => record,
        // Without the record an ordinary registration is still an ordinary one.
        Err(_)
            if request.is_empty()
                && !inexact
                && matches!(ordinary, CaptureVerdict::Eligible(_)) =>
        {
            return Ok((ordinary, None));
        }
        Err(error) => return Err(error),
    };
    let stored = record.entry(Flow::Capture, &ep.guid).map(|e| e.choices);
    let mut start = stored;
    let mut request = *request;
    if request.from_previous_port {
        let endpoints = os.list_capture_endpoints()?;
        let facts: Vec<PortFacts<'_>> = endpoints.iter().map(port_facts).collect();
        // Looked for again here: the app's word that there is one is not enough.
        let Some(former) = former_port(&ep.guid, &facts) else {
            return Ok((
                CaptureVerdict::Ineligible {
                    reason: "no_previous_port",
                },
                None,
            ));
        };
        start = start.or_else(|| record.entry(Flow::Capture, former).map(|e| e.choices));
        if record.blocks_exclusive(Flow::Capture, former) {
            request.exclusive_blocked = request.exclusive_blocked.or(Some(true));
        }
    }
    let choices = request.over(start.unwrap_or_default());
    if stored.is_none()
        && !inexact
        && choices == settings::Choices::default()
        && !request.enhancements
        && request.exclusive_blocked.is_none()
    {
        return Ok((ordinary, None));
    }
    let planned =
        match settings::plan_microphone(os, &record, ep, existing, choices, &request, mic_apo) {
            Ok(planned) => planned,
            Err(settings::Refusal::Reason(reason)) => {
                return Ok((CaptureVerdict::Ineligible { reason }, None));
            }
            Err(settings::Refusal::Os(error)) => return Err(error),
        };
    Ok(match evaluate_capture(&planned.view, host, mic_apo) {
        CaptureVerdict::Eligible(plan) => (
            CaptureVerdict::Eligible(CapturePlan {
                composite_prior: None,
                composite_planned: planned
                    .plan
                    .final_list(SettingKey::ModeList)
                    .unwrap_or(plan.composite_planned),
                already_listed: capture_endpoint_listed(ep),
                needs_composite_write: false,
                modes_prior: None,
                modes_planned: planned.modes,
                needs_modes_write: false,
            }),
            Some(planned.plan),
        ),
        refused => (refused, None),
    })
}

/// Whether an ordinary registration, whose way back is the journal's lists of strings, would not
/// give back exactly what is there now: the value's type, its terminators, spaces or an empty list
/// would be lost, or the journal still holds the list from before one that somebody wrote since.
fn journal_would_lose<O: Os>(
    os: &mut O,
    guid: &str,
    plan: &CapturePlan,
    existing: Option<&EndpointEntry>,
) -> Result<bool, OsError> {
    for (key, written, prior) in [
        (
            SettingKey::ModeList,
            plan.needs_composite_write,
            &plan.composite_prior,
        ),
        (
            SettingKey::ModeEffectModes,
            plan.needs_modes_write,
            &plan.modes_prior,
        ),
    ] {
        if written
            && os.read_setting(Flow::Capture, guid, key)?
                != prior.as_deref().map(settings::RawValue::multi_sz)
        {
            return Ok(true);
        }
    }
    Ok(plan.needs_modes_write
        && existing
            .and_then(|entry| entry.modes_written.as_ref())
            .is_some_and(|written| Some(written) != plan.modes_prior.as_ref()))
}

/// A capture endpoint as the search for a device's former port sees it.
pub(crate) fn port_facts(ep: &CaptureEndpointSnapshot) -> PortFacts<'_> {
    PortFacts {
        endpoint: &ep.guid,
        container: ep.container_id.as_deref(),
        registered: capture_endpoint_listed(ep),
        present: ep.present,
    }
}

#[allow(clippy::too_many_arguments)]
fn register_capture_endpoint<O: Os>(
    os: &mut O,
    ep: &CaptureEndpointSnapshot,
    plan: &CapturePlan,
    journal: &mut Option<Journal>,
    run_id: &str,
    dll_path: &str,
    host: &HostFacts,
    existed_journal: bool,
    existing_entry: Option<&EndpointEntry>,
    chosen: Option<&settings::Plan>,
) -> Result<bool, OsError> {
    let journal_before = journal.clone();
    let com_before = os.read_capture_com_state()?;
    let context_before = match os.read_capture_endpoint(&ep.guid) {
        Ok(Some(fresh)) => fresh.context_key_present,
        Ok(None) => ep.context_key_present,
        Err(_) => ep.context_key_present,
    };
    let desired = desired_capture_com_state(dll_path);
    let result = register_capture_endpoint_inner(
        os,
        ep,
        plan,
        journal,
        run_id,
        dll_path,
        host,
        existing_entry,
        chosen,
    );
    if let Err(error) = result {
        // Roll back every piece this failed attempt may have written: lists to what this run
        // found, a newly created context key, capture COM (when it was not already desired and no
        // list still needs it), and the journal itself.
        let mut undone = undo_capture_list_writes(os, &ep.guid, plan).is_ok();
        if let Some(chosen) = chosen {
            undone &= chosen.undo(os).is_ok();
        }
        if !context_before
            && let Ok(Some(after)) = os.read_capture_endpoint(&ep.guid)
            && !capture_endpoint_listed(&after)
            && after.context_key_present
        {
            undone &= os.delete_capture_context_keys(&ep.guid).is_ok();
        }
        if !com_matches(&com_before, &desired)
            && (undone || !any_capture_reference_left(os).unwrap_or(true))
        {
            let _ = os.restore_capture_com_state(&com_before);
        }
        // The journal written ahead is the only note of what could not be taken back: it stays
        // for `remove` and the next `repair` then.
        if undone {
            restore_capture_journal_after_failure(os, &journal_before, existed_journal);
            *journal = journal_before;
        }
        return Err(error);
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn register_capture_endpoint_inner<O: Os>(
    os: &mut O,
    ep: &CaptureEndpointSnapshot,
    plan: &CapturePlan,
    journal: &mut Option<Journal>,
    run_id: &str,
    dll_path: &str,
    host: &HostFacts,
    existing_entry: Option<&EndpointEntry>,
    chosen: Option<&settings::Plan>,
) -> Result<bool, OsError> {
    // Validate DLL path is the compiled-in one (same check as render).
    let desired_dll = decide::dll_path(&host.program_files);
    let dll_str = desired_dll.to_string_lossy().into_owned();
    if dll_path != dll_str {
        return Err(OsError::new("capture dll path", 5));
    }
    let Some(sid) = host.console_user_sid.clone() else {
        return Err(OsError::new("capture console sid", 5));
    };
    let desired = desired_capture_com_state(dll_path);
    let current_com = os.read_capture_com_state()?;
    let com_stale = !com_matches(&current_com, &desired);
    let context_existed = os
        .read_capture_endpoint(&ep.guid)?
        .ok_or(OsError::new("capture endpoint gone", 2))?
        .context_key_present;
    // Idempotent path-E run: nothing to write but, at most, the context key's DACL; do not touch
    // the journal.
    if !com_stale
        && context_existed
        && !plan.needs_composite_write
        && !plan.needs_modes_write
        && existing_entry.is_some()
        && match chosen {
            Some(chosen) => !chosen.changes_anything(),
            None => {
                matches!(normalized_list(&ep.composite_mfx), Ok(Some(ref l)) if l == &plan.composite_planned)
                    && matches!(normalized_list(&ep.capture_modes), Ok(Some(ref l)) if l == &plan.modes_planned)
            }
        }
    {
        return Ok(os.ensure_capture_context_keys(&ep.guid, &sid)?.changed);
    }
    if journal.is_none() {
        *journal = Some(new_journal(run_id, dll_path));
    }
    let j = journal.as_mut().ok_or(OsError::new("capture journal", 5))?;
    if com_stale {
        if !j.capture_com_written {
            j.capture_com_prior = Some(current_com.clone());
            j.capture_com_written = true;
        }
        j.capture_com_changed_by_run = Some(run_id.to_owned());
    }
    // The journal comes before everything it describes. `context_created` in particular is
    // written before the key is made: a run cut short in between would otherwise leave a key that
    // the next one takes for somebody else's and never deletes. It stays true across
    // re-registrations when we created the key originally (or recreate a deleted one now); a key
    // that existed before any CrossFX run is never ours to delete.
    let mut entry = capture_entry_from_plan(&ep.guid, plan, ep, existing_entry, run_id);
    if !context_existed {
        entry.context_created = true;
        entry.context_prior_existed = false;
    } else if existing_entry.is_none() {
        entry.context_created = false;
        entry.context_prior_existed = true;
    }
    if let Some(chosen) = chosen {
        // From here on the settings record holds the way back of both lists. It is on disk before
        // the journal lets go of what it knew about the mode list, so one of them always knows. The
        // journal keeps an ordinary entry, which an older helper can still take out.
        chosen.write_ahead(os)?;
        entry.composite_written = vec![CAPTURE_CLSID.to_owned()];
        entry.modes_prior = None;
        entry.modes_written = None;
    }
    j.endpoints
        .retain(|e| !(e.flow == "capture" && e.guid == ep.guid));
    j.endpoints.push(entry);
    write_capture_journal(os, j)?;
    let mut changed = false;
    // COM registration (only if not matching desired), before any list names the class.
    if com_stale {
        os.write_capture_com(dll_path)?;
        if !com_matches(&os.read_capture_com_state()?, &desired) {
            return Err(OsError::new("capture COM read-back", 13));
        }
        changed = true;
    }
    // Context keys with protected DACL.
    changed |= os.ensure_capture_context_keys(&ep.guid, &sid)?.changed;
    if let Some(chosen) = chosen {
        chosen.write_values(os)?;
        changed |= chosen.changes_anything();
    }
    // Write the sole composite MFX list and the mode list, read back; the caller undoes a mismatch.
    if plan.needs_composite_write {
        let fresh = os
            .read_capture_endpoint(&ep.guid)?
            .ok_or(OsError::new("capture endpoint gone", 2))?;
        match normalized_list(&fresh.composite_mfx) {
            Ok(ref current) if current.as_ref() == Some(&plan.composite_planned) => {}
            Ok(ref current)
                if current.is_none() || current.as_ref() == plan.composite_prior.as_ref() =>
            {
                os.set_capture_mfx(&ep.guid, &plan.composite_planned)?;
                changed = true;
            }
            Ok(ref current)
                if current
                    .as_ref()
                    .is_some_and(|l| list_is_exact_ours(l, CAPTURE_CLSID)) =>
            {
                changed = true;
            }
            _ => {
                return Err(OsError::new("capture composite CAS", 13));
            }
        }
        let after = os
            .read_capture_endpoint(&ep.guid)?
            .ok_or(OsError::new("capture endpoint gone", 2))?;
        if !matches!(normalized_list(&after.composite_mfx), Ok(Some(ref l)) if l == &plan.composite_planned)
        {
            return Err(OsError::new("capture composite read-back", 13));
        }
    }
    if plan.needs_modes_write {
        let fresh = os
            .read_capture_endpoint(&ep.guid)?
            .ok_or(OsError::new("capture endpoint gone", 2))?;
        match normalized_list(&fresh.capture_modes) {
            Ok(ref current) if current.as_ref() == Some(&plan.modes_planned) => {}
            Ok(ref current)
                if current.is_none() || current.as_ref() == plan.modes_prior.as_ref() =>
            {
                os.set_capture_modes(&ep.guid, &plan.modes_planned)?;
                changed = true;
            }
            _ => {
                return Err(OsError::new("capture modes CAS", 13));
            }
        }
        let after = os
            .read_capture_endpoint(&ep.guid)?
            .ok_or(OsError::new("capture endpoint gone", 2))?;
        if !matches!(normalized_list(&after.capture_modes), Ok(Some(ref l)) if l == &plan.modes_planned)
        {
            return Err(OsError::new("capture modes read-back", 13));
        }
    }
    Ok(changed)
}

/// Restore the capture journal to its state before a failed registration write, or delete a
/// journal this run created when there was none before.
fn restore_capture_journal_after_failure<O: Os>(
    os: &mut O,
    before: &Option<Journal>,
    existed_journal: bool,
) {
    match before {
        Some(journal) => {
            let _ = os.write_journal(journal);
        }
        None => {
            if !existed_journal {
                let _ = os.delete_journal();
            }
        }
    }
}

/// Undo what a failed registration run may have written into the lists of `guid`: only a list
/// `plan` meant to write and that holds the planned value goes back to what this run found there.
/// The journal's entry cannot decide this: on a repair it is the earlier registration's, whose
/// prior lies before that registration, and following it would remove a working microphone.
fn undo_capture_list_writes<O: Os>(
    os: &mut O,
    guid: &str,
    plan: &CapturePlan,
) -> Result<(), OsError> {
    let Some(ep) = os.read_capture_endpoint(guid)? else {
        return Ok(());
    };
    let holds = |value: &FxValue<Vec<String>>, planned: &[String]| matches!(normalized_list(value), Ok(Some(ref list)) if list == planned);
    let mut result = Ok(());
    if plan.needs_composite_write && holds(&ep.composite_mfx, &plan.composite_planned) {
        result = match &plan.composite_prior {
            Some(prior) => os.set_capture_mfx(guid, prior),
            None => os.delete_capture_mfx(guid),
        };
    }
    if plan.needs_modes_write && holds(&ep.capture_modes, &plan.modes_planned) {
        result = result.and(match &plan.modes_prior {
            Some(prior) => os.set_capture_modes(guid, prior),
            None => os.delete_capture_modes(guid),
        });
    }
    result
}

fn revert_capture_endpoint<O: Os>(os: &mut O, entry: &EndpointEntry) -> Result<(), OsError> {
    let gone = os.read_capture_endpoint(&entry.guid)?.is_none();
    settings::restore(os, Flow::Capture, &entry.guid, gone)?;
    if let Ok(Some(ep)) = os.read_capture_endpoint(&entry.guid)
        && matches!(normalized_list(&ep.composite_mfx), Ok(Some(ref l)) if l == &entry.composite_written)
    {
        match &entry.composite_prior {
            Some(prior) => os.set_capture_mfx(&entry.guid, prior)?,
            None => os.delete_capture_mfx(&entry.guid)?,
        }
    }
    if let Some(written) = &entry.modes_written
        && let Ok(Some(ep)) = os.read_capture_endpoint(&entry.guid)
        && matches!(normalized_list(&ep.capture_modes), Ok(Some(ref l)) if l == written)
    {
        match &entry.modes_prior {
            Some(prior) => os.set_capture_modes(&entry.guid, prior)?,
            None => os.delete_capture_modes(&entry.guid)?,
        }
    }
    Ok(())
}

/// The hidden SYSTEM verb `task-c` (executed by the scheduled task `CrossFX Engine Repair`):
/// reads the console user's `mic_apo_due` once. Absent/unreadable/no console user → no change.
/// Empty → removes every capture registration. A GUID X → removes every capture registration
/// except X and those `mic_apo_keep` names as only unplugged (never adds). Never restarts Audiosrv, never writes `Disable_SysFx` or vendor values,
/// never touches foreign CLSIDs; with a missing/tampered journal it performs a bounded rescan
/// removing only our CLSID from capture `,14` and leaves the mode list alone (safe direction).
pub fn task_c<O: Os>(os: &mut O, mic_apo: MicApo) -> CaptureReport {
    let mut out = CaptureReport::default();
    let due = os.read_mic_apo_due();
    let keep = if mic_apo == MicApo::None {
        None
    } else {
        match due.as_deref() {
            None => {
                out.lines
                    .push("task-c: mic_apo_due absent or unreadable; nothing changed".to_owned());
                // Strictly no change: registrations, COM, context and task are left untouched.
                return out;
            }
            Some("") => None,
            Some(text) if text.trim().is_empty() => None,
            Some(text) => match canonical_due(text) {
                Some(guid) => Some(guid),
                None => {
                    out.lines.push(format!(
                        "task-c: mic_apo_due {:?} is not a valid endpoint id; removing ours",
                        text.trim()
                    ));
                    None
                }
            },
        }
    };
    let journal_valid = load_capture_journal(os);
    let had_journal = journal_valid.is_some();
    let mut journal = journal_valid;
    let keep = kept_microphones(os, keep.as_deref());
    match remove_capture_entries_except(os, &mut journal, &keep, had_journal) {
        Ok((changed, failed)) => {
            out.changed = changed;
            out.failed = failed > 0;
            if failed > 0 {
                out.lines
                    .push(format!("task-c: {failed} capture endpoint(s) not removed"));
            } else if changed {
                out.lines.push(
                    "task-c: removed capture registrations that are no longer due".to_owned(),
                );
            }
        }
        Err(error) => {
            out.failed = true;
            out.lines.push(format!("task-c: read failed: {error}"));
        }
    }
    if let Err(error) = cleanup_capture_com_if_unreferenced(os, &mut journal, true) {
        out.failed = true;
        out.lines
            .push(format!("task-c: capture cleanup failed: {error}"));
    }
    if !out.failed {
        clear_capture_pending_if_stale_or_unreferenced(os);
    }
    if had_journal
        && let Some(j) = journal.as_ref()
        && let Err(error) = write_capture_journal(os, j)
    {
        out.failed = true;
        out.lines
            .push(format!("task-c: journal write failed: {error}"));
    }
    out
}

/// Capture cleanup for full `remove`/`unhook` (and rollback for `--record-id`): removes every
/// capture registration (or only entries added by `rollback_of`), deletes capture COM and context
/// keys once zero references remain, deletes the `CrossFX Engine Repair` task on full unhook, and
/// strips capture entries from the journal so the render flow sees only render entries.
pub fn cleanup_for_removal<O: Os>(
    os: &mut O,
    rollback_of: Option<&str>,
    delete_task: bool,
) -> CaptureReport {
    let mut out = CaptureReport::default();
    let had_journal = matches!(os.read_journal(), Ok(JournalRead::Present(_)));
    let mut journal = load_capture_journal(os);
    let before_journal = journal.clone();
    let mut changed = false;
    let mut failed = false;
    if let Some(run_id) = rollback_of {
        // Roll back only capture entries added by this run (CAS restore prior / delete lists).
        if let Some(j) = journal.as_mut() {
            let entries: Vec<EndpointEntry> = j
                .endpoints
                .iter()
                .filter(|e| e.flow == "capture" && e.added_by == run_id)
                .cloned()
                .collect();
            for entry in entries {
                match revert_capture_endpoint(os, &entry) {
                    Ok(()) => {
                        changed = true;
                        // Remove a context key this run created (or found under our prior
                        // journal without a prior owner) once the endpoint no longer lists us.
                        if entry.context_created || !entry.context_prior_existed {
                            let still_listed = os
                                .read_capture_endpoint(&entry.guid)
                                .ok()
                                .flatten()
                                .is_some_and(|ep| capture_endpoint_listed(&ep));
                            if !still_listed && os.delete_capture_context_keys(&entry.guid).is_ok()
                            {
                                changed = true;
                            }
                        }
                        j.endpoints
                            .retain(|e| !(e.flow == "capture" && e.guid == entry.guid));
                    }
                    Err(error) => {
                        failed = true;
                        out.lines
                            .push(format!("capture rollback {}: {error}", entry.guid));
                    }
                }
            }
            if j.capture_com_changed_by_run.as_deref() == Some(run_id) {
                if let Some(prior) = j.capture_com_prior.clone() {
                    match os.restore_capture_com_state(&prior) {
                        Ok(()) => changed = true,
                        Err(error) => {
                            failed = true;
                            out.lines.push(format!("capture COM rollback: {error}"));
                        }
                    }
                } else if os.remove_capture_com().is_ok() {
                    changed = true;
                }
                j.capture_com_written = false;
                j.capture_com_prior = None;
                j.capture_com_changed_by_run = None;
            }
            // A run that installed the repair task rolls it back too when no capture reference
            // remains (a second run's rollback keeps the task of the earlier registration).
            if !failed
                && let Ok(false) = any_capture_reference_left(os)
                && os.delete_engine_repair_task().unwrap_or(false)
            {
                changed = true;
            }
            if validate_journal(j) && had_journal && Some(&*j) != before_journal.as_ref() {
                let _ = os.write_journal(j);
            }
        }
    } else {
        // Full removal: CAS-remove every capture entry/endpoint, verify zero references, then
        // remove capture COM/context keys/task. Cleanup is decided by zero remaining references,
        // never by a removed_any flag; on partial failure the journal keeps the failed entries.
        if settings::unreadable(os) {
            out.lines.push(settings::UNREADABLE.to_owned());
        }
        match remove_capture_entries_except(os, &mut journal, &[], true) {
            Ok((c, fails)) => {
                changed |= c;
                if fails > 0 {
                    failed = true;
                    out.lines.push(format!(
                        "capture: {fails} endpoint(s) could not be unhooked"
                    ));
                }
            }
            Err(error) => {
                failed = true;
                out.lines.push(format!("capture unhook failed: {error}"));
            }
        }
        // Context keys: `cas_remove_capture_endpoint` deletes one only when this journal created
        // it (`context_created`, or the journal is unavailable for the bounded rescan); a key
        // that existed before CrossFX is left alone.
        if !failed {
            match cleanup_capture_com_if_unreferenced(os, &mut journal, delete_task) {
                Ok(c) => changed |= c,
                Err(error) => {
                    failed = true;
                    out.lines.push(format!("capture cleanup failed: {error}"));
                }
            }
            if !failed && delete_task {
                clear_capture_pending_state(os);
            }
        }
        if let Some(j) = journal.as_mut() {
            if !failed {
                j.endpoints.retain(|e| e.flow != "capture");
            }
            if had_journal && Some(&*j) != before_journal.as_ref() {
                let _ = os.write_journal(j);
            }
        }
    }
    out.changed = changed;
    out.failed = failed;
    out
}

/// On `register --from-installer` (upgrade), if the capture COM class exists from an earlier
/// path E, refresh/repoint it alongside the render COM so the DLL path/version stays loadable,
/// and register the repair task again with this version's definition and DACL (the one 1.2.0-1.2.2
/// registered cannot be started by the user it was meant for). Never adds capture COM or any
/// capture endpoint; without a registered microphone no task is made.
pub fn refresh_capture_com_if_present<O: Os>(os: &mut O, host: &HostFacts) -> CaptureReport {
    let mut out = CaptureReport::default();
    if let Some(sid) = host.console_user_sid.as_deref()
        && any_capture_reference_left(os).unwrap_or(false)
        && let Err(error) = os.install_engine_repair_task(sid)
    {
        // The task of the earlier version stays, and its periodic run does the work.
        out.lines.push(format!(
            "capture: refreshing the repair task failed: {error}"
        ));
    }
    let dll = decide::dll_path(&host.program_files);
    let dll_str = dll.to_string_lossy().into_owned();
    let Ok(current) = os.read_capture_com_state() else {
        return out;
    };
    if !com_present(&current) {
        return out;
    }
    let desired = desired_capture_com_state(&dll_str);
    if com_matches(&current, &desired) || com_equals_prior(&current, &desired) {
        return out;
    }
    match os.write_capture_com(&dll_str) {
        Ok(()) => {
            out.changed = true;
            out.lines
                .push("capture: refreshed the existing capture COM registration".to_owned());
        }
        Err(error) => {
            out.failed = true;
            out.lines
                .push(format!("capture COM refresh failed: {error}"));
        }
    }
    out
}

/// Finalize (pending removal after restart): remove any leftover capture CLSID/COM/context/task.
pub fn finalize_cleanup<O: Os>(os: &mut O) -> CaptureReport {
    cleanup_for_removal(os, None, true)
}

/// Whether any capture registration remains (listed endpoint, capture journal ownership, or the
/// capture COM class). A render-only pending removal uses this so its finalizer never cleans the
/// microphone side.
pub fn capture_registration_present<O: Os>(os: &mut O) -> bool {
    if let Ok(JournalRead::Present(journal)) = os.read_journal()
        && (journal.endpoints.iter().any(|e| e.flow == "capture") || journal.capture_com_written)
    {
        return true;
    }
    if any_capture_reference_left(os).unwrap_or(true) {
        return true;
    }
    matches!(os.read_capture_com_state(), Ok(com) if com_present(&com))
}

/// Plan/status JSON document for one capture endpoint.
#[derive(Debug, Clone, Serialize)]
pub struct CaptureEndpointDocument {
    /// Endpoint GUID key name.
    pub guid: String,
    /// Friendly name (diagnostics only).
    pub name: String,
    /// Eligible for capture registration.
    pub eligible: bool,
    /// Reason code when ineligible.
    pub reason: Option<&'static str>,
    /// Whether its composite MFX list currently lists the capture CLSID.
    pub already_listed: bool,
    /// `absent`, `present` or `malformed` for the composite MFX value.
    pub composite_state: &'static str,
    /// `absent`, `present` or `malformed` for the capture mode list.
    pub modes_state: &'static str,
    /// Our context key exists.
    pub context_key_present: bool,
    /// The planned sole composite list (eligible only).
    pub planned_composite: Option<Vec<String>>,
    /// The planned mode list we would write (eligible only).
    pub planned_modes: Option<Vec<String>>,
    /// This capture endpoint lists the capture CLSID while its registration waits for Audiosrv to
    /// restart.
    pub restart_pending: bool,
    /// What the user can agree to beyond the registration, and what they did.
    pub setup: MicrophoneOffers,
}

/// Plan/status JSON microphone document.
#[derive(Debug, Clone, Serialize)]
pub struct MicrophoneDocument {
    /// Console user's `mic_apo_due` (read-only), absent/unreadable = `null`.
    pub due: Option<String>,
    /// Whether this build's capture APO exists (`MIC_APO != None`).
    pub shipped: bool,
    /// The build constant (`default|communications_only|none`).
    pub mic_apo: &'static str,
    /// Which due microphone is/would be registered.
    pub eligible: bool,
    /// Reason code when the due microphone is not eligible (or `not_due`/`not_present`).
    pub reason: Option<&'static str>,
    /// Whether the due microphone currently lists the capture CLSID.
    pub listed: bool,
    /// Planned composite list for the due microphone.
    pub planned_composite: Option<Vec<String>>,
    /// Planned capture mode list for the due microphone.
    pub planned_modes: Option<Vec<String>>,
    /// The due microphone is listed while its registration waits for an Audiosrv restart.
    pub restart_pending: bool,
    /// The due microphone's [`CaptureEndpointDocument::setup`]; `null` when it is not there.
    pub setup: Option<MicrophoneOffers>,
    /// The microphones `mic_apo_keep` names: they stay registered while unplugged.
    pub kept: Vec<String>,
}

/// Read-only plan/status capture documents (`capture_endpoints`, `microphone`).
pub fn plan_capture<O: Os>(
    os: &mut O,
    host: &HostFacts,
    mic_apo: MicApo,
    view: &offers::RecordView,
) -> Result<(Vec<CaptureEndpointDocument>, MicrophoneDocument), OsError> {
    let endpoints = os.list_capture_endpoints()?;
    let aud = os.audiosrv_status().unwrap_or_default();
    let state = os.read_state().ok().flatten();
    let capture_pending = state.as_ref().is_some_and(|state| {
        capture_restart_pending_active(
            state.capture_restart_pending,
            state.capture_audiosrv_pid,
            state.capture_boot_id,
            aud.pid,
            host,
        )
    });
    let due_raw = os.read_mic_apo_due();
    let due = due_raw
        .as_deref()
        .map(str::trim)
        .map(|text| {
            if text.is_empty() {
                Some(String::new())
            } else {
                canonical_due(text)
            }
        })
        .unwrap_or(None);
    let mut docs = Vec::with_capacity(endpoints.len());
    struct DueEval {
        eligible: bool,
        reason: Option<&'static str>,
        listed: bool,
        planned_composite: Option<Vec<String>>,
        planned_modes: Option<Vec<String>>,
        setup: Option<MicrophoneOffers>,
    }
    let mut due_eval: Option<DueEval> = None;
    for ep in &endpoints {
        // With the choices on record: a microphone set up beside its maker's effects is eligible.
        let verdict = offers::verdict(os, ep, host, mic_apo, &settings::Request::default());
        let setup = offers::microphone_offers(os, ep, &endpoints, host, mic_apo, view);
        let (eligible, reason, planned_composite, planned_modes) = match verdict {
            CaptureVerdict::Eligible(plan) => (
                true,
                None,
                Some(plan.composite_planned.clone()),
                Some(plan.modes_planned.clone()),
            ),
            CaptureVerdict::Ineligible { reason } => (false, Some(reason), None, None),
        };
        let listed = capture_endpoint_listed(ep);
        if due
            .as_deref()
            .is_some_and(|d| d.eq_ignore_ascii_case(&ep.guid))
        {
            due_eval = Some(DueEval {
                eligible,
                reason,
                listed,
                planned_composite: planned_composite.clone(),
                planned_modes: planned_modes.clone(),
                setup: Some(setup.clone()),
            });
        }
        docs.push(CaptureEndpointDocument {
            guid: ep.guid.clone(),
            name: ep.friendly_name.clone(),
            eligible,
            reason,
            already_listed: listed,
            composite_state: state_of(&ep.composite_mfx),
            modes_state: state_of(&ep.capture_modes),
            context_key_present: ep.context_key_present,
            planned_composite,
            planned_modes,
            restart_pending: capture_pending && listed,
            setup,
        });
    }
    let shipped = mic_apo != MicApo::None;
    let DueEval {
        eligible,
        reason,
        listed,
        planned_composite,
        planned_modes,
        setup,
    } = match due_eval {
        Some(found) => found,
        None => {
            let note = if due.as_deref().is_some_and(|d| !d.trim().is_empty()) {
                Some("not_present")
            } else {
                Some("not_due")
            };
            DueEval {
                eligible: false,
                reason: note,
                listed: false,
                planned_composite: None,
                planned_modes: None,
                setup: None,
            }
        }
    };
    let restart_pending = capture_pending && listed;
    let microphone = MicrophoneDocument {
        due,
        shipped,
        mic_apo: mic_apo.key(),
        eligible,
        reason,
        listed,
        planned_composite,
        planned_modes,
        restart_pending,
        setup,
        kept: os
            .read_mic_apo_keep()
            .map(|text| parse_keep(&text))
            .unwrap_or_default(),
    };
    Ok((docs, microphone))
}

fn state_of(value: &FxValue<Vec<String>>) -> &'static str {
    match value {
        FxValue::Absent => "absent",
        FxValue::Present(list) if list.is_empty() => "absent",
        FxValue::Present(_) => "present",
        FxValue::Malformed => "malformed",
    }
}

/// Hook used by engine::validate_journal for capture entries: checks the compiled-in capture keys
/// and CLSID rules.
#[must_use]
pub fn journal_entry_valid(entry: &EndpointEntry, seen_guid: bool, duplicate: bool) -> bool {
    if duplicate {
        return false;
    }
    let _ = seen_guid;
    if entry.guid.is_empty() || !decide::is_braced_guid(&entry.guid) {
        return false;
    }
    if entry.composite_key != PKEY_COMPOSITE_MFX || entry.modes_key != PKEY_CAPTURE_MFX_MODES {
        return false;
    }
    if entry.added_by.is_empty() || entry.added_by.len() > 80 {
        return false;
    }
    if entry.composite_written.len() != 1
        || !entry.composite_written[0].eq_ignore_ascii_case(CAPTURE_CLSID)
    {
        return false;
    }
    // A capture write never has a prior composite list: registration only writes into an empty
    // slot (or adopts `[CAPTURE_CLSID]` alone with prior `None`). A tampered journal must not make
    // task C copy/restore any prior list.
    if entry.composite_prior.is_some() {
        return false;
    }
    if let Some(prior) = &entry.modes_prior
        && (prior.is_empty()
            || !prior.iter().all(|m| decide::is_braced_guid(m))
            || prior
                .iter()
                .enumerate()
                .any(|(i, m)| prior[..i].iter().any(|other| other.eq_ignore_ascii_case(m))))
    {
        return false;
    }
    if let Some(written) = &entry.modes_written {
        let default = written.len() == 1 && written[0].eq_ignore_ascii_case(CAPTURE_MODE_DEFAULT);
        let both = written.len() == 2
            && written[0].eq_ignore_ascii_case(CAPTURE_MODE_DEFAULT)
            && written[1].eq_ignore_ascii_case(CAPTURE_MODE_COMMUNICATIONS);
        if !(default || both) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod capture_tests {
    use super::*;
    use crate::fake::{FakeOs, bare_endpoint};

    /// Path E as an ordinary run: nothing asked for beyond the registration.
    fn path_e(
        os: &mut FakeOs,
        host: &HostFacts,
        dll_path: &str,
        run_id: Option<&str>,
        mic_apo: MicApo,
    ) -> CaptureReport {
        super::path_e(
            os,
            host,
            dll_path,
            run_id,
            mic_apo,
            &settings::Request::default(),
        )
    }
    use crate::os::{CaptureEndpointSnapshot, ComState, FxValue, desired_capture_com_state};
    use std::collections::BTreeMap;

    fn mic(guid: &str) -> CaptureEndpointSnapshot {
        CaptureEndpointSnapshot {
            guid: guid.to_owned(),
            friendly_name: "Microphone (fifine)".to_owned(),
            adapter_name: "fifine".to_owned(),
            enumerator: "USB".to_owned(),
            service: Some("usbaudio".to_owned()),
            hardware_ids: vec!["USB\\VID_1234".to_owned()],
            compatible_ids: Vec::new(),
            devnode_working: true,
            has_fx_properties: true,
            disable_sysfx: FxValue::Absent,
            effect_pack_name: FxValue::Absent,
            effect_pack_active: FxValue::Absent,
            combined_bluetooth: false,
            clsid_lists: BTreeMap::new(),
            composite_mfx: FxValue::Absent,
            capture_modes: FxValue::Absent,
            format_channels: FxValue::Present(2),
            context_key_present: false,
            container_id: None,
            present: true,
        }
    }

    const A: &str = "{11111111-1111-4111-8111-111111111111}";
    const B: &str = "{22222222-2222-4222-8222-222222222222}";

    fn host() -> HostFacts {
        FakeOs::default().host
    }

    #[test]
    fn eligibility_is_fail_closed_across_the_matrix() {
        let h = host();
        assert!(matches!(
            evaluate_capture(&mic(A), &h, MicApo::Default),
            CaptureVerdict::Eligible(_)
        ));
        assert_eq!(
            evaluate_capture(&mic(A), &h, MicApo::None),
            CaptureVerdict::Ineligible {
                reason: "mic_apo_none"
            }
        );
        let mut win10 = h.clone();
        win10.windows_build = Some(19_045);
        assert_eq!(
            evaluate_capture(&mic(A), &win10, MicApo::Default),
            CaptureVerdict::Ineligible {
                reason: "windows_10"
            }
        );
        let mut arm = h.clone();
        arm.native_arch = crate::os::NativeArch::Arm64;
        assert_eq!(
            evaluate_capture(&mic(A), &arm, MicApo::Default),
            CaptureVerdict::Ineligible { reason: "arm64" }
        );
        let mut m = mic(A);
        m.enumerator = "ROOT".to_owned();
        assert_eq!(
            evaluate_capture(&m, &h, MicApo::Default),
            CaptureVerdict::Ineligible {
                reason: "not_hardware"
            }
        );
        let mut m = mic(A);
        m.combined_bluetooth = true;
        assert_eq!(
            evaluate_capture(&m, &h, MicApo::Default),
            CaptureVerdict::Ineligible {
                reason: "not_hardware"
            }
        );
        let mut m = mic(A);
        m.service = Some("FXVAD".to_owned());
        assert_eq!(
            evaluate_capture(&m, &h, MicApo::Default),
            CaptureVerdict::Ineligible {
                reason: "fxsound_endpoint"
            }
        );
        let mut m = mic(A);
        m.has_fx_properties = false;
        assert_eq!(
            evaluate_capture(&m, &h, MicApo::Default),
            CaptureVerdict::Ineligible {
                reason: "missing_fx_properties"
            }
        );
        // Vendor CLSID in any of the lists 1, 2, 5..20 (and legacy single lists) -> vendor_effects.
        for pid in CAPTURE_CLSID_LIST_PIDS {
            if pid == 14 {
                continue;
            }
            let mut m = mic(A);
            m.clsid_lists.insert(
                pid,
                FxValue::Present(vec![format!("{{33333333-3333-4333-8333-{pid:012} }}")]),
            );
            assert_eq!(
                evaluate_capture(&m, &h, MicApo::Default),
                CaptureVerdict::Ineligible {
                    reason: "vendor_effects"
                },
                "pid {pid}"
            );
        }
        let mut m = mic(A);
        m.clsid_lists.insert(1, FxValue::Malformed);
        assert_eq!(
            evaluate_capture(&m, &h, MicApo::Default),
            CaptureVerdict::Ineligible {
                reason: "vendor_effects"
            }
        );
        let mut m = mic(A);
        m.disable_sysfx = FxValue::Present(1);
        assert_eq!(
            evaluate_capture(&m, &h, MicApo::Default),
            CaptureVerdict::Ineligible {
                reason: "enhancements_off"
            }
        );
        let mut m = mic(A);
        m.effect_pack_active = FxValue::Present(true);
        m.effect_pack_name = FxValue::Present("windows_default".to_owned());
        assert!(matches!(
            evaluate_capture(&m, &h, MicApo::Default),
            CaptureVerdict::Eligible(_)
        ));
        m.effect_pack_name = FxValue::Present("Vendor DSP".to_owned());
        assert_eq!(
            evaluate_capture(&m, &h, MicApo::Default),
            CaptureVerdict::Ineligible {
                reason: "effect_pack"
            }
        );
        let mut m = mic(A);
        for channels in [1, 4, 8] {
            m.format_channels = FxValue::Present(channels);
            assert!(!matches!(
                evaluate_capture(&m, &h, MicApo::Default),
                CaptureVerdict::Ineligible { .. }
            ));
        }
        m.format_channels = FxValue::Present(9);
        assert_eq!(
            evaluate_capture(&m, &h, MicApo::Default),
            CaptureVerdict::Ineligible {
                reason: "device_format"
            }
        );
        let mut m = mic(A);
        m.format_channels = FxValue::Absent;
        assert_eq!(
            evaluate_capture(&m, &h, MicApo::Default),
            CaptureVerdict::Ineligible {
                reason: "device_format"
            }
        );
        // Idempotent re-register: `,14` already holds only our capture CLSID.
        let mut m = mic(A);
        m.composite_mfx = FxValue::Present(vec![CAPTURE_CLSID.to_owned()]);
        m.clsid_lists
            .insert(14, FxValue::Present(vec![CAPTURE_CLSID.to_owned()]));
        match evaluate_capture(&m, &h, MicApo::Default) {
            CaptureVerdict::Eligible(plan) => {
                assert!(plan.already_listed);
                assert!(!plan.needs_composite_write);
            }
            other => panic!("expected eligible, got {other:?}"),
        }
    }

    #[test]
    fn path_e_registers_only_the_due_microphone_and_at_most_one() {
        let mut fake = FakeOs {
            dll_final_present: true,
            capture_endpoints: vec![mic(A), mic(B)],
            mic_apo_due: Some(A.to_owned()),
            ..Default::default()
        };
        let h = host();
        let dll = r"C:\Program Files\CrossFX\crossfx_apo.dll";
        let report = path_e(&mut fake, &h, dll, Some("run1"), MicApo::Default);
        assert!(!report.failed, "{:?}", report.lines);
        assert!(report.changed);
        let a = fake.capture_endpoints.iter().find(|e| e.guid == A).unwrap();
        let b = fake.capture_endpoints.iter().find(|e| e.guid == B).unwrap();
        assert_eq!(
            a.composite_mfx,
            FxValue::Present(vec![CAPTURE_CLSID.to_owned()])
        );
        assert_eq!(
            a.capture_modes,
            FxValue::Present(vec![crossfx_core::apo::MODE_DEFAULT.to_owned()])
        );
        assert!(matches!(b.composite_mfx, FxValue::Absent));
        assert!(fake.capture_context_dacls.contains_key(A));
        assert!(!fake.capture_context_dacls.contains_key(B));
        assert_eq!(
            fake.capture_com.clsid_default.as_deref(),
            Some(crate::os::COM_CAPTURE_FRIENDLY_NAME)
        );
        assert!(fake.engine_repair_task_present);
        assert!(
            !fake.com.clsid_key_exists,
            "render COM untouched by capture"
        );
        // Journal carries a capture entry with compiled-in capture keys.
        let journal = fake.journal.as_ref().expect("journal");
        let entry = journal
            .endpoints
            .iter()
            .find(|e| e.flow == "capture")
            .expect("capture entry");
        assert_eq!(entry.composite_key, PKEY_COMPOSITE_MFX);
        assert_eq!(entry.modes_key, PKEY_CAPTURE_MFX_MODES);
        assert!(validate_journal(journal));
        // Idempotent second path E changes nothing.
        let writes_before = fake.journal_writes;
        let again = path_e(&mut fake, &h, dll, Some("run2"), MicApo::Default);
        assert!(!again.changed, "{:?}", again.lines);
        assert_eq!(fake.journal_writes, writes_before);
        assert_eq!(
            fake.capture_endpoints
                .iter()
                .find(|e| e.guid == A)
                .unwrap()
                .composite_mfx,
            FxValue::Present(vec![CAPTURE_CLSID.to_owned()])
        );
        // Switching the due microphone moves the registration: B registered, A removed.
        fake.mic_apo_due = Some(B.to_owned());
        let moved = path_e(&mut fake, &h, dll, Some("run3"), MicApo::Default);
        assert!(!moved.failed, "{:?}", moved.lines);
        let a = fake.capture_endpoints.iter().find(|e| e.guid == A).unwrap();
        let b = fake.capture_endpoints.iter().find(|e| e.guid == B).unwrap();
        assert!(matches!(a.composite_mfx, FxValue::Absent));
        assert_eq!(
            b.composite_mfx,
            FxValue::Present(vec![CAPTURE_CLSID.to_owned()])
        );
        assert!(a.capture_modes == FxValue::Absent);
        // Due empty removes the last registration, COM and task.
        fake.mic_apo_due = Some(String::new());
        let removed = path_e(&mut fake, &h, dll, Some("run4"), MicApo::Default);
        assert!(!removed.failed, "{:?}", removed.lines);
        let b = fake.capture_endpoints.iter().find(|e| e.guid == B).unwrap();
        assert!(matches!(b.composite_mfx, FxValue::Absent));
        assert!(b.capture_modes == FxValue::Absent);
        assert_eq!(fake.capture_com, ComState::default());
        assert!(!fake.engine_repair_task_present);
    }

    #[test]
    fn path_e_never_writes_capture_com_for_an_ineligible_microphone_and_from_installer_never_adds()
    {
        let mut fake = FakeOs {
            capture_endpoints: vec![mic(A)],
            mic_apo_due: Some(A.to_owned()),
            ..Default::default()
        };
        fake.capture_endpoints[0].clsid_lists.insert(
            5,
            FxValue::Present(vec!["{44444444-4444-4444-8444-444444444444}".into()]),
        );
        let h = host();
        let report = path_e(
            &mut fake,
            &h,
            r"C:\Program Files\CrossFX\crossfx_apo.dll",
            Some("run1"),
            MicApo::Default,
        );
        assert!(!report.failed);
        assert!(!report.changed);
        assert!(!fake.capture_com.clsid_key_exists);
        assert!(matches!(
            fake.capture_endpoints[0].composite_mfx,
            FxValue::Absent
        ));
        // From-installer refresh never creates capture COM on a clean machine.
        let mut fresh = FakeOs::default();
        let refresh = refresh_capture_com_if_present(&mut fresh, &h);
        assert!(!refresh.changed);
        assert!(!fresh.capture_com.clsid_key_exists);
        // Existing capture COM is repointed by an upgrade refresh.
        fake.capture_com = desired_capture_com_state(r"C:\Old\crossfx_apo.dll");
        let refresh = refresh_capture_com_if_present(&mut fake, &h);
        assert!(refresh.changed, "{:?}", refresh.lines);
        assert_eq!(
            fake.capture_com.inproc_default.as_deref(),
            Some(r"C:\Program Files\CrossFX\crossfx_apo.dll")
        );
    }

    #[test]
    fn path_e_leaves_the_due_microphone_alone_when_only_the_user_can_decide() {
        type Spoil = fn(&mut CaptureEndpointSnapshot);
        const VENDOR: &str = "{44444444-4444-4444-8444-444444444444}";
        let h = host();
        let dll = r"C:\Program Files\CrossFX\crossfx_apo.dll";
        let spoil: [(&str, Spoil); 2] = [
            ("vendor_effects", |ep| {
                ep.clsid_lists
                    .insert(5, FxValue::Present(vec![VENDOR.to_owned()]));
            }),
            ("enhancements_off", |ep| {
                ep.disable_sysfx = FxValue::Present(1);
            }),
        ];
        for (reason, spoil) in spoil {
            let registered = || {
                let mut fake = FakeOs {
                    capture_endpoints: vec![mic(A), mic(B)],
                    mic_apo_due: Some(A.to_owned()),
                    ..Default::default()
                };
                assert!(path_e(&mut fake, &h, dll, Some("run1"), MicApo::Default).changed);
                spoil(&mut fake.capture_endpoints[0]);
                fake
            };
            let mut fake = registered();
            let writes = fake.journal_writes;
            let endpoints = fake.capture_endpoints.clone();
            // Without the removal task the registration would be left behind for good; one that
            // was there before stays all the same.
            for no_task in [false, true] {
                fake.fail_install_repair_task = no_task;
                let report = path_e(&mut fake, &h, dll, Some("run2"), MicApo::Default);
                assert_eq!(report.failed, no_task, "{reason}: {:?}", report.lines);
                assert!(!report.changed, "{reason}: {:?}", report.lines);
                assert!(
                    report.registered && !report.needs_restart,
                    "{reason}: a pending restart of its is still one"
                );
                assert!(report.lines.iter().any(|line| line.contains(reason)));
                assert_eq!(fake.capture_endpoints, endpoints, "{reason}");
                assert_eq!(fake.journal_writes, writes, "{reason}");
                assert!(com_present(&fake.capture_com));
                assert!(fake.engine_repair_task_present);
            }
            // Any other reason still takes it out.
            let mut fake = registered();
            fake.capture_endpoints[0].combined_bluetooth = true;
            let report = path_e(&mut fake, &h, dll, Some("run2"), MicApo::Default);
            assert!(report.changed && !report.registered, "{:?}", report.lines);
            assert!(!capture_endpoint_listed(&fake.capture_endpoints[0]));
            assert!(!com_present(&fake.capture_com));
        }
    }

    #[test]
    fn task_c_removes_only_ours_and_never_adds_with_forged_or_absent_due() {
        let mut fake = FakeOs {
            capture_endpoints: vec![mic(A), mic(B)],
            mic_apo_due: Some(A.to_owned()),
            ..Default::default()
        };
        let h = host();
        let dll = r"C:\Program Files\CrossFX\crossfx_apo.dll";
        let _ = path_e(&mut fake, &h, dll, Some("run1"), MicApo::Default);
        // Due names B: task C removes A (never adds B).
        fake.mic_apo_due = Some(B.to_owned());
        let out = task_c(&mut fake, MicApo::Default);
        assert!(!out.failed);
        assert!(out.changed);
        let a = fake.capture_endpoints.iter().find(|e| e.guid == A).unwrap();
        let b = fake.capture_endpoints.iter().find(|e| e.guid == B).unwrap();
        assert!(matches!(a.composite_mfx, FxValue::Absent));
        assert!(a.capture_modes == FxValue::Absent);
        assert!(
            matches!(b.composite_mfx, FxValue::Absent),
            "task C never adds"
        );
        // Forged id: safe direction removes ours, adds nothing.
        fake.mic_apo_due = Some("{not-a-guid}".to_owned());
        let _ = task_c(&mut fake, MicApo::Default);
        assert!(matches!(
            fake.capture_endpoints[1].composite_mfx,
            FxValue::Absent
        ));
        // Register again, then absent/unreadable due means no change.
        fake.mic_apo_due = Some(A.to_owned());
        let _ = path_e(&mut fake, &h, dll, Some("run2"), MicApo::Default);
        fake.mic_apo_due = None;
        let writes_before = fake.journal_writes;
        let out = task_c(&mut fake, MicApo::Default);
        assert!(!out.changed);
        assert!(!out.failed);
        assert_eq!(fake.journal_writes, writes_before);
        assert!(
            matches!(
                fake.capture_endpoints
                    .iter()
                    .find(|e| e.guid == A)
                    .unwrap()
                    .composite_mfx,
                FxValue::Present(_)
            ),
            "absent due keeps registrations"
        );
        // Foreign entries in ,14 are kept when removing ours.
        fake.capture_endpoints[0].composite_mfx = FxValue::Present(vec![
            CAPTURE_CLSID.to_owned(),
            "{55555555-5555-4555-8555-555555555555}".to_owned(),
        ]);
        fake.mic_apo_due = Some(String::new());
        let out = task_c(&mut fake, MicApo::Default);
        assert!(!out.failed, "{:?}", out.lines);
        assert_eq!(
            fake.capture_endpoints[0].composite_mfx,
            FxValue::Present(vec!["{55555555-5555-4555-8555-555555555555}".to_owned()])
        );
        assert_eq!(fake.capture_endpoints[0].disable_sysfx, FxValue::Absent);
    }

    #[test]
    fn closure_covers_removal_and_journal_tamper_validation() {
        let mut fake = FakeOs {
            capture_endpoints: vec![mic(A)],
            mic_apo_due: Some(A.to_owned()),
            ..Default::default()
        };
        let h = host();
        let dll = r"C:\Program Files\CrossFX\crossfx_apo.dll";
        let _ = path_e(&mut fake, &h, dll, Some("run1"), MicApo::Default);
        let out = cleanup_for_removal(&mut fake, None, true);
        assert!(!out.failed, "{:?}", out.lines);
        assert!(matches!(
            fake.capture_endpoints[0].composite_mfx,
            FxValue::Absent
        ));
        assert!(!fake.engine_repair_task_present);
        assert_eq!(fake.capture_com, ComState::default());
        // Journal validation refuses a forged capture entry with foreign keys/CLSIDs.
        let good = EndpointEntry {
            flow: "capture".to_owned(),
            guid: A.to_owned(),
            composite_key: PKEY_COMPOSITE_MFX.to_owned(),
            composite_prior: None,
            composite_written: vec![CAPTURE_CLSID.to_owned()],
            modes_key: PKEY_CAPTURE_MFX_MODES.to_owned(),
            modes_prior: None,
            modes_written: Some(vec![crossfx_core::apo::MODE_DEFAULT.to_owned()]),
            context_created: true,
            context_prior_existed: false,
            added_by: "run1".to_owned(),
        };
        assert!(journal_entry_valid(&good, true, false));
        let mut forged = good.clone();
        forged.composite_written = vec!["{66666666-6666-4666-8666-666666666666}".to_owned()];
        assert!(!journal_entry_valid(&forged, true, false));
        let mut forged = good.clone();
        forged.composite_key = decide::PKEY_COMPOSITE_EFX.to_owned();
        assert!(!journal_entry_valid(&forged, true, false));
        let mut forged = good.clone();
        forged.added_by.clear();
        assert!(!journal_entry_valid(&forged, true, false));
        let _ = bare_endpoint(A);
    }

    #[test]
    fn due_record_full_endpoint_ids_normalize_across_path_e_task_c_and_plan() {
        let full_a = format!("{{0.0.1.00000000}}.{A}");
        let full_b = format!("{{0.0.1.00000000}}.{B}");
        let h = host();
        let dll = r"C:\Program Files\CrossFX\crossfx_apo.dll";
        // Full endpoint id written by the app: path E registers the bare key.
        let mut fake = FakeOs {
            capture_endpoints: vec![mic(A), mic(B)],
            mic_apo_due: Some(full_a.clone()),
            ..Default::default()
        };
        let report = path_e(&mut fake, &h, dll, Some("run1"), MicApo::Default);
        assert!(!report.failed, "{:?}", report.lines);
        assert_eq!(
            fake.capture_endpoints[0].composite_mfx,
            FxValue::Present(vec![CAPTURE_CLSID.to_owned()])
        );
        let view = offers::record_view(&mut fake);
        let (_, microphone) = plan_capture(&mut fake, &h, MicApo::Default, &view).expect("plan");
        assert_eq!(microphone.due.as_deref(), Some(A));
        assert!(microphone.listed);
        assert!(microphone.restart_pending);
        // Task C with the full id of the same microphone keeps it; another full id removes it.
        let kept = task_c(&mut fake, MicApo::Default);
        assert!(!kept.failed && !kept.changed, "{:?}", kept.lines);
        assert!(capture_endpoint_listed(&fake.capture_endpoints[0]));
        fake.mic_apo_due = Some(full_b.clone());
        let removed = task_c(&mut fake, MicApo::Default);
        assert!(!removed.failed && removed.changed, "{:?}", removed.lines);
        assert!(!capture_endpoint_listed(&fake.capture_endpoints[0]));
        // Bare GUID is accepted identically.
        fake.mic_apo_due = Some(A.to_owned());
        let bare = path_e(&mut fake, &h, dll, Some("run2"), MicApo::Default);
        assert!(!bare.failed, "{:?}", bare.lines);
        assert!(capture_endpoint_listed(&fake.capture_endpoints[0]));
        let bare_task = task_c(&mut fake, MicApo::Default);
        assert!(!bare_task.failed && !bare_task.changed);
    }

    #[test]
    fn absent_or_unreadable_due_is_no_change_and_empty_or_none_clears() {
        let h = host();
        let dll = r"C:\Program Files\CrossFX\crossfx_apo.dll";
        let mut fake = FakeOs {
            capture_endpoints: vec![mic(A)],
            mic_apo_due: Some(A.to_owned()),
            ..Default::default()
        };
        let _ = path_e(&mut fake, &h, dll, Some("run1"), MicApo::Default);
        assert!(capture_endpoint_listed(&fake.capture_endpoints[0]));
        // Absent/unreadable due record (`None`): path E and task C change nothing.
        fake.mic_apo_due = None;
        let before = fake.capture_endpoints.clone();
        let no_change = path_e(&mut fake, &h, dll, Some("run2"), MicApo::Default);
        assert!(
            !no_change.changed && !no_change.failed,
            "{:?}",
            no_change.lines
        );
        assert_eq!(fake.capture_endpoints, before);
        assert!(fake.engine_repair_task_present);
        let task_no_change = task_c(&mut fake, MicApo::Default);
        assert!(!task_no_change.changed && !task_no_change.failed);
        assert_eq!(fake.capture_endpoints, before);
        // MIC_APO None removes all even when the due record is absent.
        let cleared = path_e(&mut fake, &h, dll, Some("run3"), MicApo::None);
        assert!(!cleared.failed, "{:?}", cleared.lines);
        assert!(!capture_endpoint_listed(&fake.capture_endpoints[0]));
        assert_eq!(fake.capture_com, ComState::default());
        assert!(!fake.engine_repair_task_present);
        // Re-register, then the explicit empty string removes all in task C too.
        fake.mic_apo_due = Some(A.to_owned());
        let _ = path_e(&mut fake, &h, dll, Some("run4"), MicApo::Default);
        fake.mic_apo_due = Some(String::new());
        let task_empty = task_c(&mut fake, MicApo::Default);
        assert!(!task_empty.failed && task_empty.changed);
        assert!(!capture_endpoint_listed(&fake.capture_endpoints[0]));
        // MIC_APO = None clears every capture registration/task/COM in task C even when the
        // due record is absent or unreadable.
        fake.mic_apo_due = Some(A.to_owned());
        let _ = path_e(&mut fake, &h, dll, Some("run5"), MicApo::Default);
        assert!(capture_endpoint_listed(&fake.capture_endpoints[0]));
        assert!(fake.engine_repair_task_present);
        fake.mic_apo_due = None;
        let task_none = task_c(&mut fake, MicApo::None);
        assert!(
            !task_none.failed && task_none.changed,
            "{:?}",
            task_none.lines
        );
        assert!(!capture_endpoint_listed(&fake.capture_endpoints[0]));
        assert_eq!(fake.capture_com, ComState::default());
        assert!(!fake.engine_repair_task_present);
    }

    #[test]
    fn capture_pending_is_written_ahead_before_the_list_and_restored_on_failure() {
        let h = host();
        let dll = r"C:\Program Files\CrossFX\crossfx_apo.dll";
        let mut fake = FakeOs {
            capture_endpoints: vec![mic(A)],
            mic_apo_due: Some(A.to_owned()),
            ..Default::default()
        };
        let report = path_e(&mut fake, &h, dll, Some("run1"), MicApo::Default);
        assert!(!report.failed, "{:?}", report.lines);
        let state = fake.state.as_ref().expect("EngineState");
        assert!(
            state.capture_restart_pending,
            "write-ahead pending was recorded"
        );
        assert_eq!(state.capture_audiosrv_pid, fake.audiosrv.pid);
        assert_eq!(state.capture_boot_id, h.boot_marker);
        let write_state_at = fake
            .log
            .iter()
            .position(|entry| entry == "write_state")
            .expect("state write");
        let list_at = fake
            .log
            .iter()
            .position(|entry| entry == &format!("set_capture_mfx:{A}"))
            .expect("list write");
        assert!(
            write_state_at < list_at,
            "pending state precedes ,14: {:?}",
            fake.log
        );
        // A failed registration restores the prior (absent) state and leaves no pending flag.
        let mut failed = FakeOs {
            capture_endpoints: vec![mic(A)],
            mic_apo_due: Some(A.to_owned()),
            fail_capture_mfx_for: Some(A.to_owned()),
            ..Default::default()
        };
        let report = path_e(&mut failed, &h, dll, Some("run1"), MicApo::Default);
        assert!(report.failed);
        assert!(failed.state.is_none(), "created EngineState removed back");
        assert!(!capture_endpoint_listed(&failed.capture_endpoints[0]));
        assert!(!failed.capture_com.clsid_key_exists);
        // A prior state (render pending) is restored untouched.
        let prior = EngineState {
            restart_pending: true,
            registered: true,
            ..EngineState::fresh("1.1.5", 55, 1000, h.boot_marker)
        };
        let mut failed = FakeOs {
            capture_endpoints: vec![mic(A)],
            mic_apo_due: Some(A.to_owned()),
            fail_capture_mfx_for: Some(A.to_owned()),
            state: Some(prior.clone()),
            ..Default::default()
        };
        let report = path_e(&mut failed, &h, dll, Some("run2"), MicApo::Default);
        assert!(report.failed);
        assert_eq!(failed.state.as_ref(), Some(&prior));
        assert!(!failed.state.as_ref().unwrap().capture_restart_pending);
    }

    #[test]
    fn task_c_keeps_active_capture_pending_and_clears_stale_or_unreferenced() {
        let h = host();
        let dll = r"C:\Program Files\CrossFX\crossfx_apo.dll";
        let mut fake = FakeOs {
            capture_endpoints: vec![mic(A)],
            mic_apo_due: Some(A.to_owned()),
            ..Default::default()
        };
        let _ = path_e(&mut fake, &h, dll, Some("run1"), MicApo::Default);
        assert!(fake.state.as_ref().unwrap().capture_restart_pending);
        // Still due: the active pending add survives a task C wake.
        let out = task_c(&mut fake, MicApo::Default);
        assert!(!out.failed);
        assert!(fake.state.as_ref().unwrap().capture_restart_pending);
        // A new Audiosrv instance ends the pending add: task C clears the stale fields.
        fake.audiosrv.pid = 2000;
        let out = task_c(&mut fake, MicApo::Default);
        assert!(!out.failed);
        let state = fake.state.as_ref().unwrap();
        assert!(!state.capture_restart_pending);
        assert_eq!(state.capture_audiosrv_pid, 0);
        assert_eq!(state.capture_boot_id, 0);
        // A registration removed by task C leaves no unreferenced pending flag either.
        fake.audiosrv.pid = 1000;
        let _ = path_e(&mut fake, &h, dll, Some("run2"), MicApo::Default);
        fake.mic_apo_due = Some(String::new());
        let _ = task_c(&mut fake, MicApo::Default);
        assert!(!fake.state.as_ref().unwrap().capture_restart_pending);
    }

    #[test]
    fn eligibility_pack_and_list_rules_fail_closed_with_trim_parity() {
        let h = host();
        // Vendor pack name with Enabled absent is active (fail closed); only the exact default
        // allowlist passes, and Enabled=0 allows an inactive vendor pack.
        let mut m = mic(A);
        m.effect_pack_name = FxValue::Present("Voice Clarity".to_owned());
        assert_eq!(
            evaluate_capture(&m, &h, MicApo::Default),
            CaptureVerdict::Ineligible {
                reason: "effect_pack"
            }
        );
        m.effect_pack_active = FxValue::Present(false);
        assert!(matches!(
            evaluate_capture(&m, &h, MicApo::Default),
            CaptureVerdict::Eligible(_)
        ));
        let mut m = mic(A);
        m.effect_pack_active = FxValue::Present(true);
        m.effect_pack_name = FxValue::Absent;
        assert_eq!(
            evaluate_capture(&m, &h, MicApo::Default),
            CaptureVerdict::Ineligible {
                reason: "effect_pack"
            }
        );
        let mut m = mic(A);
        m.effect_pack_name = FxValue::Present(
            r"SWD\DRIVERENUM\{96bedf2c-18cb-4a15-b821-5e95ed0fea61}#VocaEffectPack&1&879E6FE&0"
                .to_owned(),
        );
        assert!(matches!(
            evaluate_capture(&m, &h, MicApo::Default),
            CaptureVerdict::Eligible(_)
        ));
        // Our CLSID alone in a non-composite capture list is still vendor effects.
        let mut m = mic(A);
        m.clsid_lists
            .insert(5, FxValue::Present(vec![CAPTURE_CLSID.to_owned()]));
        assert_eq!(
            evaluate_capture(&m, &h, MicApo::Default),
            CaptureVerdict::Ineligible {
                reason: "vendor_effects"
            }
        );
        // Duplicate [CAPTURE_CLSID] in ,14 is rejected; trimmed entries are accepted.
        let mut m = mic(A);
        m.composite_mfx =
            FxValue::Present(vec![CAPTURE_CLSID.to_owned(), CAPTURE_CLSID.to_owned()]);
        m.clsid_lists.insert(
            14,
            FxValue::Present(vec![CAPTURE_CLSID.to_owned(), CAPTURE_CLSID.to_owned()]),
        );
        assert_eq!(
            evaluate_capture(&m, &h, MicApo::Default),
            CaptureVerdict::Ineligible {
                reason: "vendor_effects"
            }
        );
        let mut m = mic(A);
        let padded = format!("  {CAPTURE_CLSID}  ");
        m.composite_mfx = FxValue::Present(vec![padded.clone()]);
        m.clsid_lists.insert(14, FxValue::Present(vec![padded]));
        match evaluate_capture(&m, &h, MicApo::Default) {
            CaptureVerdict::Eligible(plan) => assert!(plan.already_listed),
            other => panic!("expected eligible, got {other:?}"),
        }
        assert!(capture_endpoint_listed(&m));
        // Mode list entries are trimmed too.
        let mut m = mic(A);
        m.capture_modes =
            FxValue::Present(vec![format!("  {}  ", crossfx_core::apo::MODE_DEFAULT)]);
        match evaluate_capture(&m, &h, MicApo::Default) {
            CaptureVerdict::Eligible(plan) => {
                assert_eq!(
                    plan.modes_prior,
                    Some(vec![crossfx_core::apo::MODE_DEFAULT.to_owned()])
                );
            }
            other => panic!("expected eligible, got {other:?}"),
        }
    }

    #[test]
    fn task_xml_and_sddl_are_fixed_and_grant_only_the_console_run_right() {
        let exe = r"C:\Program Files\CrossFX\crossfx-apo-setup.exe";
        let sid = "S-1-5-21-1001";
        let xml = engine_repair_task_xml(exe, sid).expect("xml");
        assert!(xml.contains(&format!("<Command>{exe}</Command>")));
        assert!(xml.contains("<Arguments>task-c</Arguments>"));
        assert!(xml.contains("<Interval>PT1M</Interval>"));
        assert!(xml.contains("<LogonTrigger>"));
        assert!(xml.contains("<TimeTrigger>"));
        assert!(xml.contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>"));
        assert!(xml.contains("<AllowStartOnDemand>true</AllowStartOnDemand>"));
        assert!(xml.contains("<UserId>S-1-5-18</UserId>"));
        assert!(!xml.contains(sid), "the console SID is in the SDDL only");
        let sddl = engine_repair_task_sddl(sid).expect("sddl");
        assert_eq!(sddl, "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FRFX;;;S-1-5-21-1001)");
        assert!(engine_repair_task_sddl("S-1-5-21-1001);(A;;FA;;;WD").is_err());
        assert!(engine_repair_task_sddl("not-a-sid").is_err());
        assert!(engine_repair_task_xml("", sid).is_err());
        assert!(engine_repair_task_xml("C:\\bad\"exe", sid).is_err());
        assert!(engine_repair_task_xml(exe, "bad sid").is_err());
    }

    #[test]
    fn journal_validation_is_strict_and_failed_task_c_cas_preserves_the_journal() {
        let good = EndpointEntry {
            flow: "capture".to_owned(),
            guid: A.to_owned(),
            composite_key: PKEY_COMPOSITE_MFX.to_owned(),
            composite_prior: None,
            composite_written: vec![CAPTURE_CLSID.to_owned()],
            modes_key: PKEY_CAPTURE_MFX_MODES.to_owned(),
            modes_prior: Some(vec![crossfx_core::apo::MODE_DEFAULT.to_owned()]),
            modes_written: Some(vec![crossfx_core::apo::MODE_DEFAULT.to_owned()]),
            context_created: true,
            context_prior_existed: false,
            added_by: "run1".to_owned(),
        };
        assert!(journal_entry_valid(&good, true, false));
        let mut prior = good.clone();
        prior.composite_prior = Some(vec![CAPTURE_CLSID.to_owned()]);
        assert!(!journal_entry_valid(&prior, true, false));
        let mut dup_prior = good.clone();
        dup_prior.modes_prior = Some(vec![
            crossfx_core::apo::MODE_DEFAULT.to_owned(),
            crossfx_core::apo::MODE_DEFAULT.to_owned(),
        ]);
        assert!(!journal_entry_valid(&dup_prior, true, false));
        let mut bad_modes = good.clone();
        bad_modes.modes_written = Some(vec![crossfx_core::apo::MODE_COMMUNICATIONS.to_owned()]);
        assert!(!journal_entry_valid(&bad_modes, true, false));
        let mut two_dup = good.clone();
        two_dup.modes_written = Some(vec![
            crossfx_core::apo::MODE_DEFAULT.to_owned(),
            crossfx_core::apo::MODE_DEFAULT.to_owned(),
        ]);
        assert!(!journal_entry_valid(&two_dup, true, false));

        let h = host();
        let dll = r"C:\Program Files\CrossFX\crossfx_apo.dll";
        let mut fake = FakeOs {
            capture_endpoints: vec![mic(A)],
            mic_apo_due: Some(String::new()),
            ..Default::default()
        };
        fake.mic_apo_due = Some(A.to_owned());
        let _ = path_e(&mut fake, &h, dll, Some("run1"), MicApo::Default);
        fake.mic_apo_due = Some(String::new());
        fake.fail_read_endpoint = Some(A.to_owned());
        let out = task_c(&mut fake, MicApo::Default);
        assert!(out.failed, "{:?}", out.lines);
        let journal = fake.journal.as_ref().expect("journal kept");
        assert!(
            journal.endpoints.iter().any(|e| e.flow == "capture"),
            "failed CAS keeps the capture journal entry"
        );
        // A capture endpoint list error fails task C instead of reading as clean.
        fake.fail_read_endpoint = None;
        // Register again (the failed CAS kept the journal entry and the list), then make the
        // rescan list read fail: task C must report failure, not a clean rescan.
        let _ = path_e(&mut fake, &h, dll, Some("run2"), MicApo::Default);
        fake.fail_list_capture_endpoints = true;
        let out = task_c(&mut fake, MicApo::Default);
        assert!(out.failed, "{:?}", out.lines);
        assert!(
            out.lines.iter().any(|line| line.contains("read failed")),
            "{:?}",
            out.lines
        );
    }

    #[test]
    fn context_and_com_errors_roll_back_every_capture_piece() {
        let h = host();
        let dll = r"C:\Program Files\CrossFX\crossfx_apo.dll";
        // A context-key failure after the list/COM writes rolls back the list, COM, pending state
        // and journal.
        let mut fake = FakeOs {
            capture_endpoints: vec![mic(A)],
            mic_apo_due: Some(A.to_owned()),
            fail_context_for: Some(A.to_owned()),
            ..Default::default()
        };
        let report = path_e(&mut fake, &h, dll, Some("run1"), MicApo::Default);
        assert!(report.failed, "{:?}", report.lines);
        assert!(!capture_endpoint_listed(&fake.capture_endpoints[0]));
        assert!(!fake.capture_endpoints[0].context_key_present);
        assert_eq!(fake.capture_com, ComState::default());
        assert!(fake.state.is_none(), "write-ahead pending restored");
        assert!(fake.journal.is_none(), "journal rolled back");
        // A COM write failure is rolled back too and leaves no list/context/state.
        let mut fake = FakeOs {
            capture_endpoints: vec![mic(A)],
            mic_apo_due: Some(A.to_owned()),
            fail_write_com: true,
            ..Default::default()
        };
        let report = path_e(&mut fake, &h, dll, Some("run1"), MicApo::Default);
        assert!(report.failed, "{:?}", report.lines);
        assert!(!capture_endpoint_listed(&fake.capture_endpoints[0]));
        assert_eq!(fake.capture_com, ComState::default());
        assert!(fake.state.is_none());
    }

    #[test]
    fn task_install_failure_rolls_back_the_new_capture_registration() {
        let h = host();
        let dll = r"C:\Program Files\CrossFX\crossfx_apo.dll";
        let mut fake = FakeOs {
            capture_endpoints: vec![mic(A)],
            mic_apo_due: Some(A.to_owned()),
            fail_install_repair_task: true,
            ..Default::default()
        };
        let report = path_e(&mut fake, &h, dll, Some("run1"), MicApo::Default);
        assert!(report.failed, "{:?}", report.lines);
        assert!(!report.registered);
        assert!(!capture_endpoint_listed(&fake.capture_endpoints[0]));
        assert!(!fake.capture_endpoints[0].context_key_present);
        assert_eq!(fake.capture_com, ComState::default());
        assert!(!fake.engine_repair_task_present);
        assert!(fake.state.is_none(), "write-ahead pending restored");
        // A wake failure is only a best-effort miss: the registration stays valid.
        let mut fake = FakeOs {
            capture_endpoints: vec![mic(A)],
            mic_apo_due: Some(A.to_owned()),
            fail_wake_repair_task: true,
            ..Default::default()
        };
        let report = path_e(&mut fake, &h, dll, Some("run1"), MicApo::Default);
        assert!(!report.failed, "{:?}", report.lines);
        assert!(capture_endpoint_listed(&fake.capture_endpoints[0]));
        assert!(fake.engine_repair_wake_calls >= 1);
    }

    #[test]
    fn cleanup_uses_references_and_rollback_removes_created_context_and_task() {
        let h = host();
        let dll = r"C:\Program Files\CrossFX\crossfx_apo.dll";
        // Orphan COM/task with no endpoint reference is cleaned by a full removal.
        let mut orphan = FakeOs {
            capture_com: desired_capture_com_state(r"C:\Program Files\CrossFX\crossfx_apo.dll"),
            engine_repair_task_present: true,
            mic_apo_due: Some(String::new()),
            ..Default::default()
        };
        let out = cleanup_for_removal(&mut orphan, None, true);
        assert!(!out.failed, "{:?}", out.lines);
        assert_eq!(orphan.capture_com, ComState::default());
        assert!(!orphan.engine_repair_task_present);

        // Rollback of a run removes the endpoint, its created context key, COM and repair task.
        let mut fake = FakeOs {
            capture_endpoints: vec![mic(A)],
            ..Default::default()
        };
        fake.mic_apo_due = Some(A.to_owned());
        let report = path_e(&mut fake, &h, dll, Some("run1"), MicApo::Default);
        assert!(!report.failed, "{:?}", report.lines);
        assert!(fake.capture_context_dacls.contains_key(A));
        assert!(fake.engine_repair_task_present);
        let rolled = cleanup_for_removal(&mut fake, Some("run1"), true);
        assert!(!rolled.failed, "{:?}", rolled.lines);
        assert!(!capture_endpoint_listed(&fake.capture_endpoints[0]));
        assert!(!fake.capture_context_dacls.contains_key(A));
        assert!(!fake.engine_repair_task_present);
        assert_eq!(fake.capture_com, ComState::default());
        // Second rollback keeps an earlier registration intact.
        let mut fake = FakeOs {
            capture_endpoints: vec![mic(A)],
            mic_apo_due: Some(A.to_owned()),
            ..Default::default()
        };
        let _ = path_e(&mut fake, &h, dll, Some("run1"), MicApo::Default);
        let _ = path_e(&mut fake, &h, dll, Some("run2"), MicApo::Default);
        let _ = cleanup_for_removal(&mut fake, Some("run2"), true);
        assert!(capture_endpoint_listed(&fake.capture_endpoints[0]));
        assert!(fake.engine_repair_task_present);
    }

    #[test]
    fn context_created_flag_survives_rewrites_and_foreign_context_is_kept() {
        let h = host();
        let dll = r"C:\Program Files\CrossFX\crossfx_apo.dll";
        let mut fake = FakeOs {
            capture_endpoints: vec![mic(A)],
            ..Default::default()
        };
        fake.mic_apo_due = Some(A.to_owned());
        let _ = path_e(&mut fake, &h, dll, Some("run1"), MicApo::Default);
        assert!(
            fake.journal
                .as_ref()
                .unwrap()
                .endpoints
                .iter()
                .any(|e| e.flow == "capture" && e.context_created)
        );
        // Force a rewrite while the context key we created still exists: it stays ours.
        fake.capture_endpoints[0].composite_mfx = FxValue::Absent;
        fake.capture_endpoints[0]
            .clsid_lists
            .insert(14, FxValue::Absent);
        let _ = path_e(&mut fake, &h, dll, Some("run2"), MicApo::Default);
        let entry = fake
            .journal
            .as_ref()
            .unwrap()
            .endpoints
            .iter()
            .find(|e| e.flow == "capture")
            .expect("capture entry");
        assert!(entry.context_created);
        assert!(!entry.context_prior_existed);
        let _ = cleanup_for_removal(&mut fake, None, true);
        assert!(!fake.capture_context_dacls.contains_key(A));

        // A context key that existed before CrossFX is never deleted by removal.
        let mut foreign = FakeOs {
            capture_endpoints: vec![mic(A)],
            ..Default::default()
        };
        foreign.capture_endpoints[0].context_key_present = true;
        foreign
            .capture_context_dacls
            .insert(A.to_owned(), "S-1-5-21-1001".to_owned());
        foreign.mic_apo_due = Some(A.to_owned());
        let _ = path_e(&mut foreign, &h, dll, Some("run1"), MicApo::Default);
        let entry = foreign
            .journal
            .as_ref()
            .unwrap()
            .endpoints
            .iter()
            .find(|e| e.flow == "capture")
            .expect("capture entry");
        assert!(!entry.context_created);
        assert!(entry.context_prior_existed);
        let _ = cleanup_for_removal(&mut foreign, None, true);
        assert!(
            foreign.capture_context_dacls.contains_key(A),
            "a foreign context key is left alone"
        );
    }
}
