//! The in-memory fake of [`crate::os::Os`] for the helper's tests: every endpoint, registry value,
//! service state and fault is held in memory; nothing here touches the real registry, services or
//! devices. It logs every call so tests can assert that `plan`/`status` never write and never read
//! the admin-only journal value, and that every refusal happens before any write.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use crossfx_hardening::Refusal;

use crate::settings::{Flow, RawValue, Record, RecordRead, SettingKey};

use crate::os::{
    AudiosrvStatus, ComState, ContextResult, DllFinalize, DllStatus, EndpointSnapshot, EngineState,
    FxList, FxValue, HostFacts, Journal, JournalRead, NativeArch, Os, OsError, desired_com_state,
};

/// The fake system of the helper's tests. All fields are public so tests can arrange a state or a
/// fault; the `fail_*` fields are persistent unless noted.
#[derive(Debug, Clone)]
pub struct FakeOs {
    /// Program Files in the fake (never read from the environment).
    pub program_files: String,
    /// Host facts returned by `host_facts` (program_files is taken from `program_files`).
    pub host: HostFacts,
    /// Whether `host_facts` fails.
    pub fail_host_facts: bool,
    /// Audiosrv status.
    pub audiosrv: AudiosrvStatus,
    /// Whether `audiosrv_status` fails.
    pub fail_audiosrv_status: bool,
    /// The final DLL exists.
    pub dll_final_present: bool,
    /// The final DLL's PE machine is native.
    pub dll_final_pe_ok: bool,
    /// The staged `.new` exists.
    pub dll_staged_present: bool,
    /// The staged `.new`'s PE machine is native.
    pub dll_staged_pe_ok: bool,
    /// A `.old` file is present (after a staged replacement).
    pub dll_old_present: bool,
    /// Whether `finalize_dll` fails with an OS error.
    pub fail_finalize_dll: bool,
    /// Render endpoint snapshots (all render; capture does not exist in 1.2.0).
    pub endpoints: Vec<EndpointSnapshot>,
    /// The DACL marker (the console SID) of each context key.
    pub context_dacls: BTreeMap<String, String>,
    /// Machine-registered CLSIDs (copy bound; `Classes\CLSID\{cls}\InprocServer32`).
    pub machine_clsids: BTreeSet<String>,
    /// The current COM/AudioEngine state.
    pub com: ComState,
    /// Saved `audio_mode` of the active console user.
    pub saved_audio_mode: Option<String>,
    /// Endpoints with an active render session.
    pub active_sessions: BTreeSet<String>,
    /// If true, `active_render_sessions` fails closed (`true`) regardless of the set.
    pub active_check_error: bool,
    /// Every `active_render_sessions` call's GUID list.
    pub active_check_calls: Vec<Vec<String>>,
    /// Capture endpoints with an active recording session.
    pub active_capture: BTreeSet<String>,
    /// If true, `active_capture_sessions` fails closed (`true`).
    pub active_capture_check_error: bool,
    /// Every `active_capture_sessions` call's GUID list.
    pub active_capture_check_calls: Vec<Vec<String>>,
    /// The admin-only journal value.
    pub journal: Option<Journal>,
    /// The journal value is unreadable/malformed.
    pub journal_tampered: bool,
    /// The readable EngineState.
    pub state: Option<EngineState>,
    /// Whether `read_state` fails.
    pub fail_read_state: bool,
    /// `now_filetime`'s answer (tests may set it).
    pub now: u64,
    /// The run-id counter for `new_run_id`.
    pub run_counter: u32,
    /// A one-shot refusal from `begin_change` (simulates not elevated / wrong place / busy lock).
    pub fail_begin_change: Option<Refusal>,
    /// Every method call, in order (`method` or `method:guid`).
    pub log: Vec<String>,
    /// Counter of `write_journal` calls.
    pub journal_writes: u32,
    /// Counter of `list_endpoints` calls.
    pub list_endpoint_calls: u32,
    /// Fail `list_endpoints` on this 1-based call number.
    pub fail_list_endpoints_at: Option<u32>,
    /// Fail `read_journal`.
    pub fail_read_journal: bool,
    /// Fail `write_journal` on this 1-based call number.
    pub fail_write_journal_at: Option<u32>,
    /// Fail every `write_journal`.
    pub fail_write_journal: bool,
    /// Fail `delete_journal`.
    pub fail_delete_journal: bool,
    /// Fail `write_state`.
    pub fail_write_state: bool,
    /// Fail `delete_state`.
    pub fail_delete_state: bool,
    /// Fail `read_com_state`.
    pub fail_read_com: bool,
    /// Fail `write_com`.
    pub fail_write_com: bool,
    /// Write COM but corrupt a value (read-back mismatch).
    pub corrupt_com_write: bool,
    /// Fail `restore_com_state`.
    pub fail_restore_com: bool,
    /// Fail `remove_com`.
    pub fail_remove_com: bool,
    /// Fail `read_endpoint` for this GUID.
    pub fail_read_endpoint: Option<String>,
    /// The endpoint disappears the first time `read_endpoint` is called (the no-endpoint race
    /// between the eligibility precheck and the registration loop): the list becomes empty.
    pub disappear_on_first_read: bool,
    /// Fail `set_fx_list`/`delete_fx_list` for this `(guid, list)`.
    pub fail_fx_list_for: Option<(String, FxList)>,
    /// Fail `set_composite` for this GUID.
    pub fail_composite_write_for: Option<String>,
    /// Write a composite without our CLSID (read-back mismatch), one-shot for this GUID.
    pub drop_clsid_on_composite_write: Option<String>,
    /// Fail `delete_composite` for this GUID.
    pub fail_delete_composite_for: Option<String>,
    /// Fail `set_modes` for this GUID.
    pub fail_modes_write_for: Option<String>,
    /// Write modes as an empty list (read-back mismatch), one-shot for this GUID.
    pub drop_modes_on_write: Option<String>,
    /// Fail `delete_modes` for this GUID.
    pub fail_delete_modes_for: Option<String>,
    /// Fail `ensure_context_keys` for this GUID.
    pub fail_context_for: Option<String>,
    /// Fail `delete_context_keys` for this GUID.
    pub fail_delete_context_for: Option<String>,
    /// Fail `restart_audiosrv`.
    pub fail_restart_audio: bool,
    /// Fixed `HKLM\SOFTWARE\CrossFX` outcome values returned by `fxvad_outcome`.
    pub fxvad_outcome: Option<u32>,
    /// Fixed `HKLM\SOFTWARE\CrossFX` outcome time returned by `fxvad_outcome`.
    pub fxvad_outcome_time: Option<u64>,
    /// Fail `fxvad_outcome`.
    pub fail_fxvad_outcome: bool,
    /// Fail `remove_old_dll`.
    pub fail_remove_old_dll: bool,
    /// The scheduled finalize task is present.
    pub finalize_task_present: bool,
    /// Fail `schedule_finalize_task`.
    pub fail_schedule_finalize: bool,
    /// Fail `delete_finalize_task` while the task is present.
    pub fail_delete_finalize: bool,
    /// `crossfx.exe` is in the installation folder.
    pub app_installed: bool,
    /// Whether `schedule_file_cleanup_after_exit` spawned the fixed cleanup wrapper.
    pub file_cleanup_spawned: bool,
    /// Fail `schedule_file_cleanup_after_exit`.
    pub fail_file_cleanup: bool,
    /// Capture endpoint snapshots (microphones).
    pub capture_endpoints: Vec<crate::os::CaptureEndpointSnapshot>,
    /// The DACL marker (console SID) of each capture context key.
    pub capture_context_dacls: BTreeMap<String, String>,
    /// The current capture COM/AudioEngine state.
    pub capture_com: ComState,
    /// The active console user's `mic_apo_due` (`Some("")` = no longer due, `None` = absent).
    pub mic_apo_due: Option<String>,
    /// The `CrossFX Engine Repair` task is present.
    pub engine_repair_task_present: bool,
    /// The console SID the task was installed with (last successful install).
    pub engine_repair_task_console_sid: Option<String>,
    /// How many times the console app woke the repair task.
    pub engine_repair_wake_calls: u32,
    /// Fail `install_engine_repair_task`.
    pub fail_install_repair_task: bool,
    /// Fail `delete_engine_repair_task`.
    pub fail_delete_repair_task: bool,
    /// Make `wake_engine_repair_task` report failure (false).
    pub fail_wake_repair_task: bool,
    /// Capture endpoint GUIDs written by `set_capture_mfx` (fault injection helper).
    pub fail_capture_mfx_for: Option<String>,
    /// Fail `list_capture_endpoints` (CAS rescan error handling).
    pub fail_list_capture_endpoints: bool,
    /// The console user's `mic_apo_keep`.
    pub mic_apo_keep: Option<String>,
    /// The console user's `apo_output_due`.
    pub apo_output_due: Option<String>,
    /// The exact bytes of endpoint values: the switches live here alone; a list's entry counts
    /// while it still says what the snapshot's list says.
    pub raw_settings: BTreeMap<(Flow, String, SettingKey), RawValue>,
    /// The record of changed endpoint values.
    pub settings_record: Option<Record>,
    /// The record is there but not one of ours.
    pub settings_record_unreadable: bool,
    /// Fail `read_settings_record`.
    pub fail_read_settings_record: bool,
    /// How many changing calls were made.
    pub mutations: u32,
    /// Fail the changing call of this 1-based number, once.
    pub fail_mutation_at: Option<u32>,
    /// And the changing call right after that one as well.
    pub fail_next_too: bool,
    /// The process dies after this many changing calls: every later one fails.
    pub dead_after: Option<u32>,
    /// Every write of an endpoint value fails, as if Windows denied it.
    pub fail_write_setting: bool,
}

impl Default for FakeOs {
    fn default() -> Self {
        Self {
            program_files: r"C:\Program Files".to_owned(),
            host: HostFacts {
                windows_build: Some(26_300),
                native_arch: NativeArch::X64,
                sac_enforcing: false,
                program_files: PathBuf::from(r"C:\Program Files"),
                console_user_sid: Some("S-1-5-21-1001".to_owned()),
                original_fxsound_installed: false,
                original_fxsound_running: false,
                boot_marker: 134_000_000_000_000_000,
            },
            fail_host_facts: false,
            audiosrv: AudiosrvStatus {
                running: true,
                pid: 1000,
            },
            fail_audiosrv_status: false,
            dll_final_present: true,
            dll_final_pe_ok: true,
            dll_staged_present: false,
            dll_staged_pe_ok: false,
            dll_old_present: false,
            fail_finalize_dll: false,
            endpoints: Vec::new(),
            context_dacls: BTreeMap::new(),
            machine_clsids: BTreeSet::new(),
            com: ComState::default(),
            saved_audio_mode: None,
            active_sessions: BTreeSet::new(),
            active_check_error: false,
            active_check_calls: Vec::new(),
            active_capture: BTreeSet::new(),
            active_capture_check_error: false,
            active_capture_check_calls: Vec::new(),
            journal: None,
            journal_tampered: false,
            state: None,
            fail_read_state: false,
            now: 134_000_000_000_000_000,
            run_counter: 0,
            fail_begin_change: None,
            log: Vec::new(),
            journal_writes: 0,
            list_endpoint_calls: 0,
            fail_list_endpoints_at: None,
            fail_read_journal: false,
            fail_write_journal_at: None,
            fail_write_journal: false,
            fail_delete_journal: false,
            fail_write_state: false,
            fail_delete_state: false,
            fail_read_com: false,
            fail_write_com: false,
            corrupt_com_write: false,
            fail_restore_com: false,
            fail_remove_com: false,
            fail_read_endpoint: None,
            disappear_on_first_read: false,
            fail_fx_list_for: None,
            fail_composite_write_for: None,
            drop_clsid_on_composite_write: None,
            fail_delete_composite_for: None,
            fail_modes_write_for: None,
            drop_modes_on_write: None,
            fail_delete_modes_for: None,
            fail_context_for: None,
            fail_delete_context_for: None,
            fail_restart_audio: false,
            fxvad_outcome: None,
            fxvad_outcome_time: None,
            fail_fxvad_outcome: false,
            fail_remove_old_dll: false,
            finalize_task_present: false,
            fail_schedule_finalize: false,
            fail_delete_finalize: false,
            app_installed: false,
            file_cleanup_spawned: false,
            fail_file_cleanup: false,
            capture_endpoints: Vec::new(),
            capture_context_dacls: BTreeMap::new(),
            capture_com: ComState::default(),
            mic_apo_due: None,
            engine_repair_task_present: false,
            engine_repair_task_console_sid: None,
            engine_repair_wake_calls: 0,
            fail_install_repair_task: false,
            fail_delete_repair_task: false,
            fail_wake_repair_task: false,
            fail_capture_mfx_for: None,
            fail_list_capture_endpoints: false,
            mic_apo_keep: None,
            apo_output_due: None,
            raw_settings: BTreeMap::new(),
            settings_record: None,
            settings_record_unreadable: false,
            fail_read_settings_record: false,
            mutations: 0,
            fail_mutation_at: None,
            fail_next_too: false,
            dead_after: None,
            fail_write_setting: false,
        }
    }
}

use std::path::PathBuf;

impl FakeOs {
    fn log(&mut self, call: impl Into<String>) {
        self.log.push(call.into());
    }

    fn gate(&mut self, call: &'static str) -> Result<(), OsError> {
        self.mutations += 1;
        if self.fail_mutation_at == Some(self.mutations)
            || (self.fail_next_too
                && self.fail_mutation_at.map(|at| at + 1) == Some(self.mutations))
            || self.dead_after.is_some_and(|last| self.mutations > last)
        {
            return Err(OsError::new(call, 5));
        }
        Ok(())
    }

    /// A list value of an endpoint's snapshot, by its settings key.
    fn typed_list(&mut self, guid: &str, key: SettingKey) -> Option<&mut FxValue<Vec<String>>> {
        let ep = self.capture_endpoints.iter_mut().find(|e| e.guid == guid)?;
        Some(match key {
            SettingKey::ModeList => &mut ep.composite_mfx,
            SettingKey::ModeEffectModes => &mut ep.capture_modes,
            SettingKey::StreamList => ep.clsid_lists.entry(13).or_insert(FxValue::Absent),
            _ => ep.clsid_lists.entry(15).or_insert(FxValue::Absent),
        })
    }

    /// `Disable_SysFx` as Windows reads it: `FxProperties` first.
    fn refresh_disable_sysfx(&mut self, flow: Flow, guid: &str) {
        let value = [
            SettingKey::EnhancementsOffFx,
            SettingKey::EnhancementsOffProperties,
        ]
        .iter()
        .find_map(|key| self.raw_settings.get(&(flow, guid.to_owned(), *key)))
        .map_or(FxValue::Absent, |value| {
            value.number().map_or(FxValue::Malformed, FxValue::Present)
        });
        match flow {
            Flow::Capture => {
                if let Some(ep) = self.capture_endpoints.iter_mut().find(|e| e.guid == guid) {
                    ep.disable_sysfx = value;
                }
            }
            Flow::Render => {
                if let Some(ep) = self.find_ep_mut(guid) {
                    ep.disable_sysfx = value;
                }
            }
        }
    }

    /// Set an endpoint value as somebody else would, without a trace in the log or the faults.
    pub fn put_setting(
        &mut self,
        flow: Flow,
        guid: &str,
        key: SettingKey,
        value: Option<RawValue>,
    ) {
        if key.is_list() {
            let typed = match &value {
                None => FxValue::Absent,
                Some(value) => value.strings().map_or(FxValue::Malformed, FxValue::Present),
            };
            if let Some(list) = self.typed_list(guid, key) {
                *list = typed.clone();
            }
            if key == SettingKey::ModeList
                && let Some(ep) = self.capture_endpoints.iter_mut().find(|e| e.guid == guid)
            {
                ep.clsid_lists.insert(14, typed);
            }
        }
        let id = (flow, guid.to_owned(), key);
        match value {
            Some(value) => drop(self.raw_settings.insert(id, value)),
            None => drop(self.raw_settings.remove(&id)),
        }
        if matches!(
            key,
            SettingKey::EnhancementsOffFx | SettingKey::EnhancementsOffProperties
        ) {
            self.refresh_disable_sysfx(flow, guid);
        }
    }

    /// An endpoint value as it is.
    pub fn setting(&mut self, flow: Flow, guid: &str, key: SettingKey) -> Option<RawValue> {
        let raw = self
            .raw_settings
            .get(&(flow, guid.to_owned(), key))
            .cloned();
        if !key.is_list() {
            return raw;
        }
        match self.typed_list(guid, key)?.clone() {
            FxValue::Absent => None,
            FxValue::Malformed => Some(raw.unwrap_or(RawValue {
                kind: 3,
                bytes: vec![1],
            })),
            FxValue::Present(list) => Some(
                raw.filter(|raw| raw.strings().as_ref() == Some(&list))
                    .unwrap_or_else(|| RawValue::multi_sz(&list)),
            ),
        }
    }

    fn find_ep(&self, guid: &str) -> Option<&EndpointSnapshot> {
        self.endpoints.iter().find(|ep| ep.guid == guid)
    }

    fn find_ep_mut(&mut self, guid: &str) -> Option<&mut EndpointSnapshot> {
        self.endpoints.iter_mut().find(|ep| ep.guid == guid)
    }

    /// Clear the call log (tests check individual steps).
    pub fn clear_log(&mut self) {
        self.log.clear();
    }

    /// Clear every fault flag (tests inject a failure, rerun after inspecting the state).
    pub fn clear_faults(&mut self) {
        self.fail_host_facts = false;
        self.fail_audiosrv_status = false;
        self.fail_finalize_dll = false;
        self.fail_list_endpoints_at = None;
        self.fail_read_journal = false;
        self.fail_write_journal_at = None;
        self.fail_write_journal = false;
        self.fail_delete_journal = false;
        self.fail_write_state = false;
        self.fail_delete_state = false;
        self.fail_read_com = false;
        self.fail_write_com = false;
        self.corrupt_com_write = false;
        self.fail_restore_com = false;
        self.fail_remove_com = false;
        self.fail_read_endpoint = None;
        self.disappear_on_first_read = false;
        self.fail_fx_list_for = None;
        self.fail_composite_write_for = None;
        self.drop_clsid_on_composite_write = None;
        self.fail_delete_composite_for = None;
        self.fail_modes_write_for = None;
        self.drop_modes_on_write = None;
        self.fail_delete_modes_for = None;
        self.fail_context_for = None;
        self.fail_delete_context_for = None;
        self.fail_restart_audio = false;
        self.fail_begin_change = None;
        self.fail_read_state = false;
        self.fail_fxvad_outcome = false;
        self.fail_remove_old_dll = false;
        self.fail_schedule_finalize = false;
        self.fail_delete_finalize = false;
        self.fail_file_cleanup = false;
        self.fail_capture_mfx_for = None;
        self.fail_list_capture_endpoints = false;
        self.fail_install_repair_task = false;
        self.fail_delete_repair_task = false;
        self.fail_wake_repair_task = false;
        self.fail_mutation_at = None;
        self.fail_next_too = false;
        self.dead_after = None;
        self.fail_write_setting = false;
        self.fail_read_settings_record = false;
    }

    /// Whether every logged call is read-only (no mutating or precondition method).
    pub fn only_read_only_calls(&self) -> bool {
        self.log.iter().all(|entry| {
            let name = entry.split(':').next().unwrap_or(entry.as_str());
            matches!(
                name,
                "host_facts"
                    | "audiosrv_status"
                    | "dll_status"
                    | "list_endpoints"
                    | "list_capture_endpoints"
                    | "read_capture_endpoint"
                    | "read_mic_apo_due"
                    | "read_mic_apo_keep"
                    | "read_apo_output_due"
                    | "read_setting"
                    | "read_settings_record"
                    | "read_capture_com_state"
                    | "read_endpoint"
                    | "machine_clsid_registered"
                    | "read_com_state"
                    | "saved_audio_mode"
                    | "now_filetime"
                    | "new_run_id"
                    | "journal_present"
                    | "read_state"
            )
        })
    }
}

impl Os for FakeOs {
    fn host_facts(&mut self) -> Result<HostFacts, OsError> {
        self.log("host_facts");
        if self.fail_host_facts {
            return Err(OsError::new("host_facts", 5));
        }
        let mut host = self.host.clone();
        host.program_files = PathBuf::from(&self.program_files);
        Ok(host)
    }

    fn audiosrv_status(&mut self) -> Result<AudiosrvStatus, OsError> {
        self.log("audiosrv_status");
        if self.fail_audiosrv_status {
            return Err(OsError::new("audiosrv_status", 5));
        }
        Ok(self.audiosrv)
    }

    fn dll_status(&mut self, _path: &Path) -> Result<DllStatus, OsError> {
        self.log("dll_status");
        Ok(DllStatus {
            final_exists: self.dll_final_present,
            final_pe_ok: self.dll_final_present && self.dll_final_pe_ok,
            staged_exists: self.dll_staged_present,
            staged_pe_ok: self.dll_staged_present && self.dll_staged_pe_ok,
        })
    }

    fn list_endpoints(&mut self) -> Result<Vec<EndpointSnapshot>, OsError> {
        self.list_endpoint_calls += 1;
        self.log("list_endpoints");
        if self.fail_list_endpoints_at == Some(self.list_endpoint_calls) {
            return Err(OsError::new("list_endpoints", 5));
        }
        Ok(self.endpoints.clone())
    }

    fn read_endpoint(&mut self, guid: &str) -> Result<Option<EndpointSnapshot>, OsError> {
        self.log(format!("read_endpoint:{guid}"));
        if self.fail_read_endpoint.as_deref() == Some(guid) {
            return Err(OsError::new("read_endpoint", 5));
        }
        if self.disappear_on_first_read {
            self.disappear_on_first_read = false;
            self.endpoints.clear();
            return Ok(None);
        }
        Ok(self.find_ep(guid).cloned())
    }

    fn machine_clsid_registered(&mut self, clsid: &str) -> bool {
        self.log("machine_clsid_registered");
        self.machine_clsids
            .iter()
            .any(|known| known.eq_ignore_ascii_case(clsid))
    }

    fn read_com_state(&mut self) -> Result<ComState, OsError> {
        self.log("read_com_state");
        if self.fail_read_com {
            return Err(OsError::new("read_com_state", 5));
        }
        Ok(self.com.clone())
    }

    fn saved_audio_mode(&mut self) -> Option<String> {
        self.log("saved_audio_mode");
        self.saved_audio_mode.clone()
    }

    fn active_render_sessions(&mut self, guids: &[String]) -> bool {
        self.log("active_render_sessions");
        self.active_check_calls.push(guids.to_vec());
        if self.active_check_error || guids.is_empty() {
            return true;
        }
        guids.iter().any(|guid| self.active_sessions.contains(guid))
    }

    fn active_capture_sessions(&mut self, guids: &[String]) -> bool {
        self.log("active_capture_sessions");
        self.active_capture_check_calls.push(guids.to_vec());
        if self.active_capture_check_error || guids.is_empty() {
            return true;
        }
        guids.iter().any(|guid| self.active_capture.contains(guid))
    }

    fn fxvad_outcome(&mut self) -> Result<(Option<u32>, Option<u64>), OsError> {
        self.log("fxvad_outcome");
        if self.fail_fxvad_outcome {
            return Err(OsError::new("fxvad_outcome", 5));
        }
        Ok((self.fxvad_outcome, self.fxvad_outcome_time))
    }

    fn now_filetime(&mut self) -> u64 {
        self.now
    }

    fn new_run_id(&mut self) -> String {
        self.run_counter += 1;
        format!("00000000-0000-4000-8000-{:012x}", self.run_counter)
    }

    fn journal_present(&mut self) -> bool {
        self.log("journal_present");
        self.journal.is_some() || self.journal_tampered
    }

    fn read_state(&mut self) -> Result<Option<EngineState>, OsError> {
        self.log("read_state");
        if self.fail_read_state {
            return Err(OsError::new("read_state", 5));
        }
        Ok(self.state.clone())
    }

    fn read_journal(&mut self) -> Result<JournalRead, OsError> {
        self.log("read_journal");
        if self.fail_read_journal {
            return Err(OsError::new("read_journal", 5));
        }
        if self.journal_tampered {
            return Ok(JournalRead::Tampered);
        }
        Ok(match &self.journal {
            Some(journal) => JournalRead::Present(journal.clone()),
            None => JournalRead::Absent,
        })
    }

    fn begin_change(&mut self, _remaining: Duration) -> Result<(), Refusal> {
        self.log("begin_change");
        if let Some(refusal) = self.fail_begin_change.take() {
            return Err(refusal);
        }
        Ok(())
    }

    fn finalize_dll(&mut self, _path: &Path) -> Result<DllFinalize, OsError> {
        self.log("finalize_dll");
        if self.fail_finalize_dll {
            return Err(OsError::new("finalize_dll", 5));
        }
        if self.dll_staged_present {
            if !self.dll_staged_pe_ok {
                return Ok(DllFinalize::WrongPe);
            }
            if self.dll_final_present {
                self.dll_old_present = true;
            }
            self.dll_final_present = true;
            self.dll_final_pe_ok = true;
            self.dll_staged_present = false;
            return Ok(DllFinalize::Replaced);
        }
        if !self.dll_final_present {
            return Ok(DllFinalize::Missing);
        }
        if !self.dll_final_pe_ok {
            return Ok(DllFinalize::WrongPe);
        }
        Ok(DllFinalize::Ready)
    }

    fn write_state(&mut self, state: &EngineState) -> Result<(), OsError> {
        self.log("write_state");
        self.gate("write_state")?;
        if self.fail_write_state {
            return Err(OsError::new("write_state", 5));
        }
        self.state = Some(state.clone());
        Ok(())
    }

    fn delete_state(&mut self) -> Result<(), OsError> {
        self.log("delete_state");
        self.gate("delete_state")?;
        if self.fail_delete_state {
            return Err(OsError::new("delete_state", 5));
        }
        self.state = None;
        Ok(())
    }

    fn write_journal(&mut self, journal: &Journal) -> Result<(), OsError> {
        self.log("write_journal");
        self.gate("write_journal")?;
        self.journal_writes += 1;
        if self.fail_write_journal || self.fail_write_journal_at == Some(self.journal_writes) {
            return Err(OsError::new("write_journal", 5));
        }
        self.journal = Some(journal.clone());
        self.journal_tampered = false;
        Ok(())
    }

    fn delete_journal(&mut self) -> Result<(), OsError> {
        self.log("delete_journal");
        self.gate("delete_journal")?;
        if self.fail_delete_journal {
            return Err(OsError::new("delete_journal", 5));
        }
        self.journal = None;
        self.journal_tampered = false;
        Ok(())
    }

    fn write_com(&mut self, dll_path: &str) -> Result<(), OsError> {
        self.log("write_com");
        self.gate("write_com")?;
        if self.fail_write_com {
            return Err(OsError::new("write_com", 5));
        }
        let mut desired = desired_com_state(dll_path);
        if self.corrupt_com_write {
            desired.threading_model = Some("Wrong".into());
        }
        self.com = desired;
        Ok(())
    }

    fn restore_com_state(&mut self, prior: &ComState) -> Result<(), OsError> {
        self.log("restore_com_state");
        self.gate("restore_com_state")?;
        if self.fail_restore_com {
            return Err(OsError::new("restore_com_state", 5));
        }
        self.com = prior.clone();
        Ok(())
    }

    fn remove_com(&mut self) -> Result<(), OsError> {
        self.log("remove_com");
        self.gate("remove_com")?;
        if self.fail_remove_com {
            return Err(OsError::new("remove_com", 5));
        }
        self.com = ComState::default();
        Ok(())
    }

    fn set_composite(&mut self, guid: &str, values: &[String]) -> Result<(), OsError> {
        self.log(format!("set_composite:{guid}"));
        self.gate("set_composite")?;
        if self.fail_composite_write_for.as_deref() == Some(guid) {
            return Err(OsError::new("set_composite", 5));
        }
        if !self.endpoints.iter().any(|ep| ep.guid == guid) {
            return Err(OsError::new("set_composite", 2));
        }
        let drop = self.drop_clsid_on_composite_write.as_deref() == Some(guid);
        if drop {
            self.drop_clsid_on_composite_write = None;
        }
        let written = if drop { Vec::new() } else { values.to_vec() };
        let ep = self.find_ep_mut(guid).expect("checked");
        ep.composite_efx = FxValue::Present(written);
        Ok(())
    }

    fn delete_composite(&mut self, guid: &str) -> Result<(), OsError> {
        self.log(format!("delete_composite:{guid}"));
        self.gate("delete_composite")?;
        if self.fail_delete_composite_for.as_deref() == Some(guid) {
            return Err(OsError::new("delete_composite", 5));
        }
        if let Some(ep) = self.find_ep_mut(guid) {
            ep.composite_efx = FxValue::Absent;
        }
        Ok(())
    }

    fn set_modes(&mut self, guid: &str, values: &[String]) -> Result<(), OsError> {
        self.log(format!("set_modes:{guid}"));
        self.gate("set_modes")?;
        if self.fail_modes_write_for.as_deref() == Some(guid) {
            return Err(OsError::new("set_modes", 5));
        }
        if !self.endpoints.iter().any(|ep| ep.guid == guid) {
            return Err(OsError::new("set_modes", 2));
        }
        let drop = self.drop_modes_on_write.as_deref() == Some(guid);
        if drop {
            self.drop_modes_on_write = None;
        }
        let written = if drop { Vec::new() } else { values.to_vec() };
        let ep = self.find_ep_mut(guid).expect("checked");
        ep.efx_modes = FxValue::Present(written);
        Ok(())
    }

    fn delete_modes(&mut self, guid: &str) -> Result<(), OsError> {
        self.log(format!("delete_modes:{guid}"));
        self.gate("delete_modes")?;
        if self.fail_delete_modes_for.as_deref() == Some(guid) {
            return Err(OsError::new("delete_modes", 5));
        }
        if let Some(ep) = self.find_ep_mut(guid) {
            ep.efx_modes = FxValue::Absent;
        }
        Ok(())
    }

    fn set_fx_list(&mut self, guid: &str, list: FxList, values: &[String]) -> Result<(), OsError> {
        self.log(format!("set_fx_list:{guid}"));
        self.gate("set_fx_list")?;
        if self
            .fail_fx_list_for
            .as_ref()
            .is_some_and(|(g, l)| g.as_str() == guid && *l == list)
        {
            return Err(OsError::new("set_fx_list", 5));
        }
        let Some(ep) = self.find_ep_mut(guid) else {
            return Err(OsError::new("set_fx_list", 2));
        };
        *match list {
            FxList::CompositeEfx => &mut ep.composite_efx,
            FxList::SingleEfx => &mut ep.single_efx,
            FxList::CompositeMfx => &mut ep.composite_mfx,
            FxList::SingleMfx => &mut ep.single_mfx,
        } = FxValue::Present(values.to_vec());
        Ok(())
    }

    fn delete_fx_list(&mut self, guid: &str, list: FxList) -> Result<(), OsError> {
        self.log(format!("delete_fx_list:{guid}"));
        self.gate("delete_fx_list")?;
        if self
            .fail_fx_list_for
            .as_ref()
            .is_some_and(|(g, l)| g.as_str() == guid && *l == list)
        {
            return Err(OsError::new("delete_fx_list", 5));
        }
        if let Some(ep) = self.find_ep_mut(guid) {
            *match list {
                FxList::CompositeEfx => &mut ep.composite_efx,
                FxList::SingleEfx => &mut ep.single_efx,
                FxList::CompositeMfx => &mut ep.composite_mfx,
                FxList::SingleMfx => &mut ep.single_mfx,
            } = FxValue::Absent;
        }
        Ok(())
    }

    fn ensure_context_keys(&mut self, guid: &str, sid: &str) -> Result<ContextResult, OsError> {
        self.log(format!("ensure_context_keys:{guid}"));
        self.gate("ensure_context_keys")?;
        if self.fail_context_for.as_deref() == Some(guid) {
            return Err(OsError::new("ensure_context_keys", 5));
        }
        let existed = match self.find_ep(guid) {
            Some(ep) => ep.context_key_present,
            None => return Err(OsError::new("ensure_context_keys", 2)),
        };
        let dacl_changed = self.context_dacls.get(guid).map(String::as_str) != Some(sid);
        if let Some(ep) = self.find_ep_mut(guid) {
            ep.context_key_present = true;
        }
        self.context_dacls.insert(guid.to_owned(), sid.to_owned());
        Ok(ContextResult {
            existed,
            changed: !existed || dacl_changed,
        })
    }

    fn delete_context_keys(&mut self, guid: &str) -> Result<(), OsError> {
        self.log(format!("delete_context_keys:{guid}"));
        self.gate("delete_context_keys")?;
        if self.fail_delete_context_for.as_deref() == Some(guid) {
            return Err(OsError::new("delete_context_keys", 5));
        }
        if let Some(ep) = self.find_ep_mut(guid) {
            ep.context_key_present = false;
        }
        self.context_dacls.remove(guid);
        Ok(())
    }

    fn restart_audiosrv(&mut self) -> Result<AudiosrvStatus, OsError> {
        self.log("restart_audiosrv");
        self.gate("restart_audiosrv")?;
        if self.fail_restart_audio {
            return Err(OsError::new("restart_audiosrv", 5));
        }
        self.audiosrv.running = true;
        self.audiosrv.pid = self.audiosrv.pid.saturating_add(1);
        Ok(self.audiosrv)
    }

    fn remove_old_dll(&mut self, _dll_path: &Path) -> Result<bool, OsError> {
        self.log("remove_old_dll");
        if self.fail_remove_old_dll {
            return Err(OsError::new("remove_old_dll", 5));
        }
        if self.dll_old_present {
            self.dll_old_present = false;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn schedule_finalize_task(&mut self) -> Result<(), OsError> {
        self.log("schedule_finalize_task");
        if self.fail_schedule_finalize {
            return Err(OsError::new("schedule_finalize_task", 5));
        }
        self.finalize_task_present = true;
        Ok(())
    }

    fn delete_finalize_task(&mut self) -> Result<(), OsError> {
        self.log("delete_finalize_task");
        if !self.finalize_task_present {
            return Ok(());
        }
        if self.fail_delete_finalize {
            return Err(OsError::new("delete_finalize_task", 5));
        }
        self.finalize_task_present = false;
        Ok(())
    }

    fn app_installed(&mut self) -> bool {
        self.app_installed
    }

    fn schedule_file_cleanup_after_exit(&mut self) -> Result<(), OsError> {
        self.log("schedule_file_cleanup_after_exit");
        if self.fail_file_cleanup {
            return Err(OsError::new("schedule_file_cleanup_after_exit", 5));
        }
        self.file_cleanup_spawned = true;
        self.dll_final_present = false;
        self.dll_staged_present = false;
        self.dll_old_present = false;
        Ok(())
    }

    fn list_capture_endpoints(
        &mut self,
    ) -> Result<Vec<crate::os::CaptureEndpointSnapshot>, OsError> {
        self.log("list_capture_endpoints");
        if self.fail_list_capture_endpoints {
            return Err(OsError::new("list_capture_endpoints", 5));
        }
        Ok(self.capture_endpoints.clone())
    }

    fn read_capture_endpoint(
        &mut self,
        guid: &str,
    ) -> Result<Option<crate::os::CaptureEndpointSnapshot>, OsError> {
        self.log(format!("read_capture_endpoint:{guid}"));
        if self.fail_read_endpoint.as_deref() == Some(guid) {
            return Err(OsError::new("read_capture_endpoint", 5));
        }
        Ok(self
            .capture_endpoints
            .iter()
            .find(|ep| ep.guid == guid)
            .cloned())
    }

    fn read_mic_apo_due(&mut self) -> Option<String> {
        self.log("read_mic_apo_due");
        self.mic_apo_due.clone()
    }

    fn read_mic_apo_keep(&mut self) -> Option<String> {
        self.log("read_mic_apo_keep");
        self.mic_apo_keep.clone()
    }

    fn read_apo_output_due(&mut self) -> Option<String> {
        self.log("read_apo_output_due");
        self.apo_output_due.clone()
    }

    fn read_setting(
        &mut self,
        flow: Flow,
        guid: &str,
        key: SettingKey,
    ) -> Result<Option<RawValue>, OsError> {
        self.log(format!("read_setting:{guid}"));
        assert!(key.allowed_on(flow), "{key:?} on {flow:?}");
        if self.fail_read_endpoint.as_deref() == Some(guid) {
            return Err(OsError::new("read_setting", 5));
        }
        Ok(self.setting(flow, guid, key))
    }

    fn write_setting(
        &mut self,
        flow: Flow,
        guid: &str,
        key: SettingKey,
        value: Option<&RawValue>,
    ) -> Result<(), OsError> {
        self.log(format!("write_setting:{guid}"));
        self.gate("write_setting")?;
        if self.fail_write_setting {
            return Err(OsError::new("write_setting", 5));
        }
        assert!(key.allowed_on(flow), "{key:?} on {flow:?}");
        let has_key = |has_fx_properties: bool| has_fx_properties || !key.in_fx_properties();
        let there = match flow {
            Flow::Capture => self
                .capture_endpoints
                .iter()
                .any(|ep| ep.guid == guid && has_key(ep.has_fx_properties)),
            Flow::Render => self
                .find_ep(guid)
                .is_some_and(|ep| has_key(ep.has_fx_properties)),
        };
        if !there {
            return Err(OsError::new("write_setting", 2));
        }
        self.put_setting(flow, guid, key, value.cloned());
        Ok(())
    }

    fn read_settings_record(&mut self) -> Result<RecordRead, OsError> {
        self.log("read_settings_record");
        if self.fail_read_settings_record {
            return Err(OsError::new("read_settings_record", 5));
        }
        if self.settings_record_unreadable {
            return Ok(RecordRead::Unreadable);
        }
        Ok(self
            .settings_record
            .clone()
            .map_or(RecordRead::Absent, RecordRead::Present))
    }

    fn write_settings_record(&mut self, record: &Record) -> Result<(), OsError> {
        self.log("write_settings_record");
        self.gate("write_settings_record")?;
        // Through the text form, as the registry would keep it.
        let text = serde_json::to_string(record).expect("record text");
        self.settings_record = Some(serde_json::from_str(&text).expect("record round trip"));
        Ok(())
    }

    fn delete_settings_record(&mut self) -> Result<(), OsError> {
        self.log("delete_settings_record");
        self.gate("delete_settings_record")?;
        self.settings_record = None;
        Ok(())
    }

    fn read_capture_com_state(&mut self) -> Result<ComState, OsError> {
        self.log("read_capture_com_state");
        if self.fail_read_com {
            return Err(OsError::new("read_capture_com_state", 5));
        }
        Ok(self.capture_com.clone())
    }

    fn write_capture_com(&mut self, dll_path: &str) -> Result<(), OsError> {
        self.log("write_capture_com");
        self.gate("write_capture_com")?;
        if self.fail_write_com {
            return Err(OsError::new("write_capture_com", 5));
        }
        self.capture_com = crate::os::desired_capture_com_state(dll_path);
        if self.corrupt_com_write {
            self.capture_com.clsid_default = Some("corrupted".to_owned());
        }
        Ok(())
    }

    fn restore_capture_com_state(&mut self, prior: &ComState) -> Result<(), OsError> {
        self.log("restore_capture_com_state");
        self.gate("restore_capture_com_state")?;
        if self.fail_restore_com {
            return Err(OsError::new("restore_capture_com_state", 5));
        }
        self.capture_com = prior.clone();
        Ok(())
    }

    fn remove_capture_com(&mut self) -> Result<(), OsError> {
        self.log("remove_capture_com");
        self.gate("remove_capture_com")?;
        if self.fail_remove_com {
            return Err(OsError::new("remove_capture_com", 5));
        }
        self.capture_com = ComState::default();
        Ok(())
    }

    fn set_capture_mfx(&mut self, guid: &str, values: &[String]) -> Result<(), OsError> {
        self.log(format!("set_capture_mfx:{guid}"));
        self.gate("set_capture_mfx")?;
        if self.fail_capture_mfx_for.as_deref() == Some(guid) {
            return Err(OsError::new("set_capture_mfx", 5));
        }
        let Some(ep) = self.capture_endpoints.iter_mut().find(|ep| ep.guid == guid) else {
            return Err(OsError::new("set_capture_mfx", 2));
        };
        let value = FxValue::Present(values.to_vec());
        ep.composite_mfx = value.clone();
        ep.clsid_lists.insert(14, value);
        Ok(())
    }

    fn delete_capture_mfx(&mut self, guid: &str) -> Result<(), OsError> {
        self.log(format!("delete_capture_mfx:{guid}"));
        self.gate("delete_capture_mfx")?;
        let Some(ep) = self.capture_endpoints.iter_mut().find(|ep| ep.guid == guid) else {
            return Err(OsError::new("delete_capture_mfx", 2));
        };
        ep.composite_mfx = FxValue::Absent;
        ep.clsid_lists.insert(14, FxValue::Absent);
        Ok(())
    }

    fn set_capture_modes(&mut self, guid: &str, values: &[String]) -> Result<(), OsError> {
        self.log(format!("set_capture_modes:{guid}"));
        self.gate("set_capture_modes")?;
        let Some(ep) = self.capture_endpoints.iter_mut().find(|ep| ep.guid == guid) else {
            return Err(OsError::new("set_capture_modes", 2));
        };
        ep.capture_modes = FxValue::Present(values.to_vec());
        Ok(())
    }

    fn delete_capture_modes(&mut self, guid: &str) -> Result<(), OsError> {
        self.log(format!("delete_capture_modes:{guid}"));
        self.gate("delete_capture_modes")?;
        let Some(ep) = self.capture_endpoints.iter_mut().find(|ep| ep.guid == guid) else {
            return Err(OsError::new("delete_capture_modes", 2));
        };
        ep.capture_modes = FxValue::Absent;
        Ok(())
    }

    fn ensure_capture_context_keys(
        &mut self,
        guid: &str,
        sid: &str,
    ) -> Result<ContextResult, OsError> {
        self.log(format!("ensure_capture_context_keys:{guid}"));
        self.gate("ensure_capture_context_keys")?;
        if self.fail_context_for.as_deref() == Some(guid) {
            return Err(OsError::new("ensure_capture_context_keys", 5));
        }
        let existed = self.capture_context_dacls.contains_key(guid);
        self.capture_context_dacls
            .insert(guid.to_owned(), sid.to_owned());
        if let Some(ep) = self.capture_endpoints.iter_mut().find(|ep| ep.guid == guid) {
            ep.context_key_present = true;
        }
        Ok(ContextResult {
            existed,
            changed: !existed,
        })
    }

    fn delete_capture_context_keys(&mut self, guid: &str) -> Result<(), OsError> {
        self.log(format!("delete_capture_context_keys:{guid}"));
        self.gate("delete_capture_context_keys")?;
        if self.fail_delete_context_for.as_deref() == Some(guid) {
            return Err(OsError::new("delete_capture_context_keys", 5));
        }
        self.capture_context_dacls.remove(guid);
        if let Some(ep) = self.capture_endpoints.iter_mut().find(|ep| ep.guid == guid) {
            ep.context_key_present = false;
        }
        Ok(())
    }

    fn install_engine_repair_task(&mut self, console_sid: &str) -> Result<(), OsError> {
        self.log("install_engine_repair_task");
        self.gate("install_engine_repair_task")?;
        if self.fail_install_repair_task {
            return Err(OsError::new("install_engine_repair_task", 5));
        }
        if !console_sid.starts_with("S-1-") {
            return Err(OsError::new("install_engine_repair_task(sid)", 87));
        }
        self.engine_repair_task_console_sid = Some(console_sid.to_owned());
        self.engine_repair_task_present = true;
        Ok(())
    }

    fn delete_engine_repair_task(&mut self) -> Result<bool, OsError> {
        self.log("delete_engine_repair_task");
        self.gate("delete_engine_repair_task")?;
        if self.fail_delete_repair_task && self.engine_repair_task_present {
            return Err(OsError::new("delete_engine_repair_task", 5));
        }
        let had = self.engine_repair_task_present;
        self.engine_repair_task_present = false;
        Ok(had)
    }

    fn wake_engine_repair_task(&mut self) -> bool {
        self.log("wake_engine_repair_task");
        self.engine_repair_wake_calls += 1;
        !self.fail_wake_repair_task && self.engine_repair_task_present
    }
}

/// A convenience for tests: build a fresh endpoint snapshot with no FX values yet.
#[must_use]
pub fn bare_endpoint(guid: &str) -> EndpointSnapshot {
    EndpointSnapshot {
        guid: guid.to_owned(),
        friendly_name: format!("Speakers {guid}"),
        adapter_name: "Realtek".to_owned(),
        enumerator: "HDAUDIO".to_owned(),
        service: Some("IntcAzAudAddService".to_owned()),
        hardware_ids: vec!["HDAUDIO\\FUNC_01&VEN_10EC".to_owned()],
        compatible_ids: Vec::new(),
        devnode_working: true,
        has_fx_properties: true,
        disable_sysfx: FxValue::Absent,
        effect_pack_active: FxValue::Absent,
        combined_bluetooth: false,
        composite_efx: FxValue::Absent,
        single_efx: FxValue::Absent,
        efx_modes: FxValue::Absent,
        composite_mfx: FxValue::Absent,
        single_mfx: FxValue::Absent,
        context_key_present: false,
    }
}
