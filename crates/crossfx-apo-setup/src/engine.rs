//! The verbs of `crossfx-apo-setup.exe` against [`Os`]: read-only `plan`/`status` (one JSON model,
//! no elevation, never writes), and the elevated mutating verbs `register`, `repair`, `remove` and
//! `unhook` (APO design rev 4 R4-D41 plus the technical-review corrections SEC-2…SEC-19).
//!
//! # Registration (`register`, `repair`)
//! 1. Elevation, placement and the APO lock (`begin_change`); host checks and — unless
//!    `register --from-installer`'s no-op/unaffected rows apply — the console user SID (SEC-5).
//! 2. The DLL is finalized first (SEC-10: a staged `.new` verified by PE machine and renamed into
//!    place; the old file becomes `.old`), before any registry mutation.
//! 3. COM/AudioEngine prior state is recorded in the write-ahead journal, written, read back and
//!    compared; then each eligible endpoint's context keys are created/verified (the exact SDDL
//!    of correction 3, renewed on every repair for a console-user switch), then its EFX lists:
//!    re-read before the write (CAS), written, read back and compared; a failure reverts that
//!    endpoint's writes.
//! 4. `EngineState` is mirrored last.
//!
//! # Removal (`remove`, `unhook`) — two phases (SEC-3, SEC-4, SEC-19, SEC-10)
//! Phase 1 CAS-unhooks endpoint lists and re-scans every render endpoint's `,15`, `,7`, `,14`, `,6`
//! lists for our CLSID. Any residue or unreadable value keeps COM/AudioEngine/context keys/journal
//! and fails with exit 20. Only when zero references remain may phase 2 (context keys, COM,
//! journal, `EngineState`) run, and then only after a successful `Audiosrv` restart (with
//! `--restart-audio`, original FxSound absent/not running, no active session on any affected
//! endpoint) or when no endpoint was involved at all. Otherwise the lists stay clear, COM and the
//! context keys stay for the old graphs, `EngineState` records `PendingRemoval = 1` with
//! `LastOutcome = pending_removal`, and exit is 0; a later `remove`/`unhook --restart-audio`
//! restarts and finalizes. `--record-id` rollback undoes only that run's additions and never
//! restarts.

use std::collections::BTreeMap;
use std::time::Duration;

use crossfx_hardening::deadline::{Deadline, SystemClock};
use serde::Serialize;

use crate::cli::ItemChoice;
use crate::decide::{
    self, DriverOutcome, EligiblePlan, FromInstallerAction, FromInstallerInput, PKEY_COMPOSITE_EFX,
    PKEY_EFX_MODES_KEY, Verdict, any_endpoint_listed, decide_with_choice,
    endpoint_composite_has_clsid, endpoints_with_reference, evaluate_endpoint,
    fxvad_driver_present, host_refusal, is_windows_11, list_contains_clsid, normalized_list,
    resolve_driver_outcome, scan_references,
};
use crate::exit::Exit;
use crate::os::{
    AudiosrvStatus, DllFinalize, EndpointEntry, EndpointSnapshot, EngineState, FxList, FxValue,
    HostFacts, JOURNAL_SCHEMA, Journal, JournalRead, NativeArch, OUTCOME_FAILED, OUTCOME_NOTHING,
    OUTCOME_PARTIAL, OUTCOME_PENDING_REMOVAL, OUTCOME_REGISTERED, OUTCOME_REMOVED,
    OUTCOME_ROLLED_BACK, Os, OsError, Stage, apo_interface_iid, boot_marker_matches,
    com_equals_prior, com_matches, com_present, desired_com_state,
};

use crate::settings;

/// The helper's crate version written into `EngineState.Version` and the journal.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Run time limit of a mutating run (`deadline` + watchdog in the entry point).
pub const RUN_LIMIT: Duration = Duration::from_secs(120);

/// What a run must have left of [`RUN_LIMIT`] to begin an Audiosrv restart. A service that answers
/// late (30 s), stops late (15 s, then 40 s more) and starts late (15 s) takes 100 s, and the
/// watchdog, 10 s behind the limit, ends the process whatever it is doing: between the stop and
/// the start that would leave the computer without sound. With less time the restart stays
/// pending, as while something plays.
const RESTART_RESERVE: Duration = Duration::from_secs(90);

fn time_to_restart(deadline: &Deadline<SystemClock>) -> bool {
    deadline.remaining() >= RESTART_RESERVE
}

/// Options of a mutating verb.
#[derive(Debug, Clone)]
pub struct Options {
    /// `register --from-installer`.
    pub from_installer: bool,
    /// `--driver-outcome`.
    pub driver_outcome: DriverOutcome,
    /// `--run-start=<FILETIME>`: resolve the driver outcome from `HKLM\SOFTWARE\CrossFX` at run
    /// time (deferred MSI `ApoRegister`), ignoring `driver_outcome`.
    pub run_start: Option<u64>,
    /// `--apo`: the user's word on the installer's APO item.
    pub apo: ItemChoice,
    /// `--record-id` (the run id; for `unhook` the rollback target).
    pub record_id: Option<String>,
    /// `--restart-audio` (the user's confirmation; installers never pass it).
    pub restart_audio: bool,
    /// `--no-restart` (always wins over `--restart-audio`).
    pub no_restart: bool,
    /// `--capture-only` (1.2.1): register/repair/remove only the microphone capture APO.
    pub capture_only: bool,
    /// `--render-only` (1.2.1): remove only the render APO.
    pub render_only: bool,
    /// What `repair`'s `--microphone-…` and `--output-…` switches ask for.
    pub setup: settings::Setup,
    /// The build's default-on constant (`APO_DEFAULT_ON`; a parameter for tests).
    pub apo_default_on: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            from_installer: false,
            driver_outcome: DriverOutcome::NotRun,
            run_start: None,
            apo: ItemChoice::Auto,
            record_id: None,
            restart_audio: false,
            no_restart: false,
            capture_only: false,
            render_only: false,
            setup: settings::Setup::default(),
            apo_default_on: decide::APO_DEFAULT_ON,
        }
    }
}

/// What a mutating verb reports: its exit code and short log lines.
#[derive(Debug, Clone)]
pub struct Report {
    /// The process exit code.
    pub exit: Exit,
    /// Lines printed to standard output.
    pub lines: Vec<String>,
}

impl Report {
    fn new(exit: Exit, line: impl Into<String>) -> Self {
        Self {
            exit,
            lines: vec![line.into()],
        }
    }

    fn with_lines(exit: Exit, mut lines: Vec<String>) -> Self {
        if lines.is_empty() {
            lines.push(format!("{} ({})", exit.code(), exit.meaning()));
        }
        Self { exit, lines }
    }
}

fn deadline_check(deadline: &Deadline<SystemClock>, step: &str) -> Result<(), Report> {
    deadline
        .check(step)
        .map_err(|timed_out| Report::new(Exit::TimeLimit, timed_out.to_string()))
}

fn begin_mutation<O: Os>(os: &mut O, deadline: &Deadline<SystemClock>) -> Result<(), Report> {
    deadline_check(deadline, "begin")?;
    os.begin_change(deadline.remaining())
        .map_err(|refusal| Report::new(Exit::of_refusal(&refusal), format!("refused: {refusal}")))
}

fn os_failure(what: &str, error: &OsError) -> Report {
    Report::new(Exit::Failed, format!("{what}: {error}"))
}

// -------------------------------------------------------------------------------------------------
// plan / status
// -------------------------------------------------------------------------------------------------

/// The read-only model `plan --json` and `status --json` print (identical in 1.2.0; rev 4 R4-D41,
/// correction 9). Never reads the admin-only journal value.
#[derive(Debug, Clone, Serialize)]
pub struct PlanDocument {
    /// The helper version.
    pub version: String,
    /// Whether this host could register the APO (Windows 11 x64, SAC not enforcing, console user
    /// SID resolved).
    pub supported: bool,
    /// The first refusal code (`windows_10`, `arm64`, `not_x64`, `smart_app_control`,
    /// `console_sid_missing`), or `None`.
    pub refusal: Option<&'static str>,
    /// Host facts.
    pub host: HostDocument,
    /// Scanned registration: COM class + AudioEngine entry + DLL present + a listed endpoint
    /// with its context key.
    pub registered: bool,
    /// The scanned parts of `registered`.
    pub registration: RegistrationDocument,
    /// `EngineState.RemovedByUser` (false when the state is absent/unreadable).
    pub removed_by_user: bool,
    /// `EngineState.RestartPending` (render registrations only).
    pub restart_pending: bool,
    /// Separate capture registration pending an Audiosrv restart (keyed to the service pid and
    /// boot marker; never sets `restart_pending`).
    pub capture_restart_pending: bool,
    /// `EngineState.PendingRemoval` (phase 1 cleared the lists; phase 2 waits for a restart).
    pub pending_removal: bool,
    /// `EngineState.LastOutcome`.
    pub last_outcome: Option<String>,
    /// `EngineState.LastError` (empty or the failed step's short code).
    pub last_error: Option<String>,
    /// The readable compact state object, or `None` when the key is absent.
    pub engine_state: Option<EngineStateDocument>,
    /// `<ProgramFiles>\CrossFX\crossfx_apo.dll`.
    pub dll_path: String,
    /// The final DLL exists.
    pub dll_exists: bool,
    /// The final DLL's PE machine is the native machine.
    pub pe_ok: bool,
    /// The staged `<final>.new` exists.
    pub dll_staged: bool,
    /// Whether the admin-only journal key exists (never reads its value).
    pub journal_present: bool,
    /// The COM/AudioEngine scan of CrossFX's fixed CLSID.
    pub com: ComDocument,
    /// Every render endpoint with its eligibility, reason and composite/modes state.
    pub endpoints: Vec<EndpointDocument>,
    /// Every capture (microphone) endpoint with its eligibility and planned registration.
    pub capture_endpoints: Vec<crate::capture::CaptureEndpointDocument>,
    /// The capture APO's microphone document (due record, eligibility, planned lists).
    pub microphone: crate::capture::MicrophoneDocument,
    /// The output `repair --output-…` would be about (`apo_output_due`).
    pub output_due: Option<String>,
    /// The record of values changed on the user's word: `absent`, `present`, or `unreadable`
    /// (damaged or of a newer version: nothing that needs it can be set up).
    pub settings_record: &'static str,
}

/// Host facts in the plan JSON.
#[derive(Debug, Clone, Serialize)]
pub struct HostDocument {
    /// `CurrentBuildNumber`.
    pub windows_build: Option<u32>,
    /// Build >= 22000.
    pub windows_11: bool,
    /// `x64`, `arm64` or `other`.
    pub native_arch: &'static str,
    /// Native x64.
    pub native_x64: bool,
    /// Smart App Control enforcing.
    pub sac_enforcing: bool,
    /// `%ProgramFiles%\FxSound LLC` exists.
    pub original_fxsound_installed: bool,
    /// `FxSound.exe` runs (or could not be checked).
    pub original_fxsound_running: bool,
    /// The console user SID resolved.
    pub console_user_sid_available: bool,
    /// `Audiosrv` runs.
    pub audiosrv_running: bool,
    /// `Audiosrv`'s process id (0 when stopped).
    pub audiosrv_pid: u32,
    /// The boot marker FILETIME.
    pub boot_marker: u64,
}

/// The scanned parts of `registered`.
#[derive(Debug, Clone, Serialize)]
pub struct RegistrationDocument {
    /// `HKLM\SOFTWARE\Classes\CLSID\{CLSID}` exists with its default value.
    pub com_class_present: bool,
    /// `Classes\AudioEngine\AudioProcessingObjects\{CLSID}` exists.
    pub audio_engine_present: bool,
    /// The final DLL exists.
    pub dll_present: bool,
    /// At least one render endpoint's composite EFX list lists CrossFX's CLSID.
    pub endpoint_listed: bool,
    /// A listed endpoint's context key exists.
    pub context_key_present: bool,
}

/// The COM/AudioEngine scan in the plan JSON.
#[derive(Debug, Clone, Serialize)]
pub struct ComDocument {
    /// `Classes\CLSID\{CLSID}` exists.
    pub clsid_present: bool,
    /// Its default value.
    pub clsid_default: Option<String>,
    /// `InprocServer32` exists.
    pub inproc_present: bool,
    /// Its default value (the DLL path).
    pub inproc_default: Option<String>,
    /// The `InprocServer32` default equals the compiled-in DLL path.
    pub inproc_matches_compiled: bool,
    /// `ThreadingModel`.
    pub threading_model: Option<String>,
    /// `AudioEngine\AudioProcessingObjects\{CLSID}` exists.
    pub audio_engine_present: bool,
}

/// One render endpoint in the plan JSON.
#[derive(Debug, Clone, Serialize)]
pub struct EndpointDocument {
    /// Endpoint GUID key name.
    pub guid: String,
    /// Friendly name (diagnostics only).
    pub name: String,
    /// Eligible for EFX registration.
    pub eligible: bool,
    /// The state/reason code when ineligible (`enhancements_off`, `effect_pack`,
    /// `combined_bluetooth`, `not_hardware`, `fxsound_endpoint`, `missing_fx_properties`,
    /// `malformed_fx`, `no_default_mode`, `vendor_without_modes`, `copy_bound`).
    pub reason: Option<&'static str>,
    /// `"efx"` (EFX only in 1.2.0).
    pub slot: &'static str,
    /// The current composite list already lists CrossFX's CLSID.
    pub already_listed: bool,
    /// `absent`, `present` or `malformed` for the composite EFX value.
    pub composite_state: &'static str,
    /// `absent`, `present` or `malformed` for the EFX modes value.
    pub modes_state: &'static str,
    /// Our context key exists under `FxProperties`.
    pub context_key_present: bool,
    /// The planned composite list (eligible endpoints only).
    pub planned_composite: Option<Vec<String>>,
    /// The planned modes list we would create (eligible endpoints only, `None` when left alone).
    pub planned_modes: Option<Vec<String>>,
    /// The two Windows switches of the output the user can agree to change.
    pub setup: crate::offers::OutputOffers,
}

/// The compact readable `EngineState` in the plan JSON (correction 6).
#[derive(Debug, Clone, Serialize)]
pub struct EngineStateDocument {
    /// `Registered`.
    pub registered: bool,
    /// `RemovedByUser`.
    pub removed_by_user: bool,
    /// `RestartPending`.
    pub restart_pending: bool,
    /// `CaptureRestartPending` (separate capture-APO pending add).
    pub capture_restart_pending: bool,
    /// `CaptureAudiosrvPid`.
    pub capture_audiosrv_pid: u32,
    /// `CaptureBootId`.
    pub capture_boot_id: u64,
    /// `PendingRemoval`.
    pub pending_removal: bool,
    /// `LastOutcome`.
    pub last_outcome: String,
    /// `LastError`.
    pub last_error: String,
    /// `RegisteredBy`.
    pub registered_by: String,
    /// `Version`.
    pub version: String,
    /// `At`.
    pub at: u64,
    /// `AudiosrvPid`.
    pub audiosrv_pid: u32,
    /// `BootId`.
    pub boot_id: u64,
}

impl From<&EngineState> for EngineStateDocument {
    fn from(state: &EngineState) -> Self {
        Self {
            registered: state.registered,
            removed_by_user: state.removed_by_user,
            restart_pending: state.restart_pending,
            capture_restart_pending: state.capture_restart_pending,
            capture_audiosrv_pid: state.capture_audiosrv_pid,
            capture_boot_id: state.capture_boot_id,
            pending_removal: state.pending_removal,
            last_outcome: state.last_outcome.clone(),
            last_error: state.last_error.clone(),
            registered_by: state.registered_by.clone(),
            version: state.version.clone(),
            at: state.at,
            audiosrv_pid: state.audiosrv_pid,
            boot_id: state.boot_id,
        }
    }
}

fn composite_state(value: &FxValue<Vec<String>>) -> &'static str {
    match normalized_list(value) {
        Ok(None) => "absent",
        Ok(Some(_)) => "present",
        Err(_) => "malformed",
    }
}

/// Compute the read-only plan/status document. Uses only read-only [`Os`] methods: no elevation,
/// no placement check, no lock, no `read_journal` (the admin-only value is never read), no writes.
///
/// # Errors
/// A read-only query failed.
pub fn plan<O: Os>(os: &mut O) -> Result<PlanDocument, OsError> {
    let host = os.host_facts()?;
    let audiosrv = os.audiosrv_status()?;
    let endpoints = os.list_endpoints()?;
    let com_state = os.read_com_state()?;
    let state = os.read_state()?;
    let journal_present = os.journal_present();
    let dll = decide::dll_path(&host.program_files);
    let dll_str = dll.to_string_lossy().into_owned();
    let dll_status = os.dll_status(&dll)?;

    let mut decisions = Vec::with_capacity(endpoints.len());
    for ep in &endpoints {
        let verdict = evaluate_endpoint(ep, &mut |cls| os.machine_clsid_registered(cls));
        decisions.push(verdict);
    }

    let win11 = is_windows_11(host.windows_build);
    let x64 = host.native_arch == NativeArch::X64;
    let refusal = host_refusal(&host);

    let com_doc = ComDocument {
        clsid_present: com_state.clsid_key_exists && com_state.clsid_default.is_some(),
        clsid_default: com_state.clsid_default.clone(),
        inproc_present: com_state.inproc_key_exists,
        inproc_default: com_state.inproc_default.clone(),
        inproc_matches_compiled: com_state.inproc_default.as_deref() == Some(dll_str.as_str()),
        threading_model: com_state.threading_model.clone(),
        audio_engine_present: com_state.audio_engine_key_exists,
    };

    let view = crate::offers::record_view(os);
    let mut endpoint_docs = Vec::with_capacity(endpoints.len());
    for (ep, verdict) in endpoints.iter().zip(&decisions) {
        let (eligible, reason, planned_composite, planned_modes) = match verdict {
            Verdict::Eligible(plan) => (
                true,
                None,
                Some(plan.composite_planned.clone()),
                plan.modes_planned.clone(),
            ),
            Verdict::Ineligible { reason } => (false, Some(*reason), None, None),
        };
        endpoint_docs.push(EndpointDocument {
            guid: ep.guid.clone(),
            name: ep.friendly_name.clone(),
            eligible,
            reason,
            slot: "efx",
            already_listed: endpoint_composite_has_clsid(ep),
            composite_state: composite_state(&ep.composite_efx),
            modes_state: composite_state(&ep.efx_modes),
            context_key_present: ep.context_key_present,
            planned_composite,
            planned_modes,
            setup: crate::offers::output_offers(os, ep, &view),
        });
    }

    let listed_and_context = endpoints
        .iter()
        .any(|ep| endpoint_composite_has_clsid(ep) && ep.context_key_present);
    let registration = RegistrationDocument {
        com_class_present: com_doc.clsid_present,
        audio_engine_present: com_doc.audio_engine_present,
        dll_present: dll_status.final_exists,
        endpoint_listed: any_endpoint_listed(&endpoints),
        context_key_present: listed_and_context,
    };
    let registered = registration.com_class_present
        && registration.audio_engine_present
        && registration.dll_present
        && registration.endpoint_listed
        && registration.context_key_present;

    let pending_removal = state.as_ref().is_some_and(|s| s.pending_removal);
    let removed_by_user = state.as_ref().is_some_and(|s| s.removed_by_user);
    let restart_pending = state.as_ref().is_some_and(|s| s.restart_pending);
    let capture_restart_pending = state.as_ref().is_some_and(|s| {
        crate::capture::capture_restart_pending_active(
            s.capture_restart_pending,
            s.capture_audiosrv_pid,
            s.capture_boot_id,
            audiosrv.pid,
            &host,
        )
    });
    let last_outcome = state.as_ref().map(|s| s.last_outcome.clone());
    let last_error = state.as_ref().map(|s| s.last_error.clone());
    let engine_state = state.as_ref().map(EngineStateDocument::from);
    let (capture_endpoints, microphone) =
        crate::capture::plan_capture(os, &host, crossfx_core::apo::MIC_APO, &view)
            .map_err(|error| OsError::new("capture plan", error.code))?;

    Ok(PlanDocument {
        version: VERSION.to_owned(),
        supported: refusal.is_none(),
        refusal,
        host: HostDocument {
            windows_build: host.windows_build,
            windows_11: win11,
            native_arch: host.native_arch.name(),
            native_x64: x64,
            sac_enforcing: host.sac_enforcing,
            original_fxsound_installed: host.original_fxsound_installed,
            original_fxsound_running: host.original_fxsound_running,
            console_user_sid_available: host.console_user_sid.is_some(),
            audiosrv_running: audiosrv.running,
            audiosrv_pid: audiosrv.pid,
            boot_marker: host.boot_marker,
        },
        registered,
        registration,
        removed_by_user,
        restart_pending,
        capture_restart_pending,
        pending_removal,
        last_outcome,
        last_error,
        engine_state,
        dll_path: dll_str,
        dll_exists: dll_status.final_exists,
        pe_ok: dll_status.final_exists && dll_status.final_pe_ok,
        dll_staged: dll_status.staged_exists,
        journal_present,
        com: com_doc,
        endpoints: endpoint_docs,
        capture_endpoints,
        microphone,
        output_due: os
            .read_apo_output_due()
            .as_deref()
            .and_then(crossfx_core::apo::canonical_endpoint_guid),
        settings_record: view.state,
    })
}

/// The text form of [`PlanDocument`] (`plan`/`status` without `--json`).
#[must_use]
pub fn plan_text(doc: &PlanDocument) -> Vec<String> {
    let mut lines = vec![
        format!("crossfx-apo-setup {}: plan", doc.version),
        format!(
            "supported: {} ({})",
            if doc.supported { "yes" } else { "no" },
            doc.refusal.unwrap_or("ready")
        ),
        format!(
            "host: windows build {}, {}, smart app control {}, console user SID {}",
            doc.host
                .windows_build
                .map_or_else(|| "unknown".into(), |b| b.to_string()),
            doc.host.native_arch,
            if doc.host.sac_enforcing {
                "enforcing"
            } else {
                "off"
            },
            if doc.host.console_user_sid_available {
                "ok"
            } else {
                "missing"
            }
        ),
        format!(
            "host: original FxSound installed {}, running {}; Audiosrv {} (pid {})",
            doc.host.original_fxsound_installed,
            doc.host.original_fxsound_running,
            if doc.host.audiosrv_running {
                "running"
            } else {
                "stopped"
            },
            doc.host.audiosrv_pid
        ),
        format!("registered: {}", doc.registered),
        format!(
            "dll: {} (exists {}, pe_ok {}, staged {})",
            doc.dll_path, doc.dll_exists, doc.pe_ok, doc.dll_staged
        ),
        format!("journal_present: {}", doc.journal_present),
        format!(
            "engine_state: removed_by_user {}, restart_pending {}, capture_restart_pending {}, pending_removal {}, last_outcome {}, last_error {}",
            doc.removed_by_user,
            doc.restart_pending,
            doc.capture_restart_pending,
            doc.pending_removal,
            doc.last_outcome.as_deref().unwrap_or("-"),
            if doc.last_error.as_deref().unwrap_or("").is_empty() {
                "-"
            } else {
                doc.last_error.as_deref().unwrap_or("")
            }
        ),
    ];
    for ep in &doc.endpoints {
        if ep.eligible {
            lines.push(format!(
                "endpoint {} ({}): eligible slot efx, already_listed {}, composite {}, modes {}, planned {}",
                ep.guid,
                ep.name,
                ep.already_listed,
                ep.composite_state,
                ep.modes_state,
                ep.planned_composite
                    .as_ref()
                    .map_or_else(|| "-".into(), |v| v.join(";"))
            ));
        } else {
            lines.push(format!(
                "endpoint {} ({}): skipped ({}) composite {}, modes {}",
                ep.guid,
                ep.name,
                ep.reason.unwrap_or("ineligible"),
                ep.composite_state,
                ep.modes_state
            ));
        }
    }
    if !doc.capture_endpoints.is_empty() || doc.microphone.due.is_some() {
        lines.push(format!(
            "microphone: due {} ({}) eligible {} reason {} listed {} restart_pending {}",
            doc.microphone.due.as_deref().unwrap_or("-"),
            if doc.microphone.shipped {
                doc.microphone.mic_apo
            } else {
                "none"
            },
            doc.microphone.eligible,
            doc.microphone.reason.unwrap_or("-"),
            doc.microphone.listed,
            doc.microphone.restart_pending
        ));
        if let Some(setup) = &doc.microphone.setup {
            lines.push(format!(
                "microphone: maker's effects {} (mode {}, beside {}, instead {}), raw {}, enhancements off {}, exclusive allowed {}, settings record {}",
                setup.vendor_effects.present,
                setup.vendor_effects.mode.unwrap_or("-"),
                setup.vendor_effects.beside,
                setup.vendor_effects.instead,
                setup.raw.on,
                setup.enhancements.off,
                setup
                    .exclusive
                    .allowed
                    .map_or_else(|| "unknown".into(), |allowed| allowed.to_string()),
                doc.settings_record
            ));
        }
        for ep in &doc.capture_endpoints {
            if ep.eligible {
                lines.push(format!(
                    "capture endpoint {} ({}): eligible, already_listed {}, composite {}, modes {}, planned {}",
                    ep.guid,
                    ep.name,
                    ep.already_listed,
                    ep.composite_state,
                    ep.modes_state,
                    ep.planned_composite
                        .as_ref()
                        .map_or_else(|| "-".into(), |v| v.join(";"))
                ));
            } else {
                lines.push(format!(
                    "capture endpoint {} ({}): skipped ({}) composite {}, modes {}",
                    ep.guid,
                    ep.name,
                    ep.reason.unwrap_or("ineligible"),
                    ep.composite_state,
                    ep.modes_state
                ));
            }
        }
    }
    lines
}

// -------------------------------------------------------------------------------------------------
// Journal validation and reconciliation
// -------------------------------------------------------------------------------------------------

fn valid_guid_list(list: &[String]) -> bool {
    !list.is_empty() && list.iter().all(|entry| decide::is_braced_guid(entry))
}

/// Validate a parsed journal (format version and every compiled-in key/entry). Any mismatch means
/// the journal was tampered or is unknown: `register`/`repair` and `unhook --record-id` refuse
/// with exit 12 without writes; full `remove`/`unhook` rescan instead.
#[must_use]
pub fn validate_journal(journal: &Journal) -> bool {
    if journal.schema != JOURNAL_SCHEMA {
        return false;
    }
    if journal.run_id.is_empty()
        || journal.run_id.len() > 80
        || journal.journal_created_by.is_empty()
        || journal.journal_created_by.len() > 80
    {
        return false;
    }
    let mut seen: Vec<&str> = Vec::new();
    for entry in &journal.endpoints {
        if entry.flow == "capture" {
            let duplicate = seen.contains(&entry.guid.as_str());
            if !crate::capture::journal_entry_valid(entry, true, duplicate) {
                return false;
            }
            seen.push(entry.guid.as_str());
            continue;
        }
        if entry.flow != "render" || !decide::is_braced_guid(&entry.guid) {
            return false;
        }
        if entry.composite_key != PKEY_COMPOSITE_EFX || entry.modes_key != PKEY_EFX_MODES_KEY {
            return false;
        }
        if entry.added_by.is_empty() || entry.added_by.len() > 80 {
            return false;
        }
        if !valid_guid_list(&entry.composite_written)
            || !list_contains_clsid(&entry.composite_written)
        {
            return false;
        }
        if entry
            .composite_prior
            .as_ref()
            .is_some_and(|prior| !valid_guid_list(prior))
        {
            return false;
        }
        if entry
            .modes_prior
            .as_ref()
            .is_some_and(|prior| !valid_guid_list(prior))
        {
            return false;
        }
        if entry.modes_written.as_ref().is_some_and(|written| {
            written.len() != 1 || !written[0].eq_ignore_ascii_case(decide::MODE_DEFAULT)
        }) {
            return false;
        }
        if seen.contains(&entry.guid.as_str()) {
            return false;
        }
        seen.push(&entry.guid);
    }
    journal.com_changed_by_run.is_none() || journal.com_prior.is_some()
}

#[allow(clippy::large_enum_variant)]
enum JournalLoad {
    Absent,
    Valid(Journal),
    Tampered,
    Error(OsError),
}

fn load_journal<O: Os>(os: &mut O) -> JournalLoad {
    match os.read_journal() {
        Ok(JournalRead::Absent) => JournalLoad::Absent,
        Ok(JournalRead::Present(journal)) => {
            if validate_journal(&journal) {
                JournalLoad::Valid(journal)
            } else {
                JournalLoad::Tampered
            }
        }
        Ok(JournalRead::Tampered) => JournalLoad::Tampered,
        Err(error) => JournalLoad::Error(error),
    }
}

/// Whether a previous **render** registration exists for `register --from-installer`: an endpoint
/// still lists our CLSID, `EngineState.Registered = 1`, or the journal is a finished ownership
/// record of a playback endpoint (not a pending removal, not removed by the user). A microphone
/// registration in the shared journal is no render registration: counting it would put the render
/// APO on every playback device of a user who only ever set the microphone up.
///
/// The `.msi` rollback of 1.2.1 and 1.2.2 wrote `Registered = 1` when only microphone entries
/// remained, so that flag is not believed when the journal knows nothing but microphones, nor
/// when it is still the rollback's own (`LastOutcome = rolled_back`) and the journal has no
/// entry: the microphone was removed since.
#[must_use]
pub fn previous_registration(
    journal: Option<&Journal>,
    state: Option<&EngineState>,
    endpoints: &[EndpointSnapshot],
) -> bool {
    if any_endpoint_listed(endpoints) {
        return true;
    }
    let capture_only_journal =
        journal.is_some_and(|j| !j.endpoints.is_empty() && !j.has_render_entries());
    let no_entries = journal.is_none_or(|j| j.endpoints.is_empty());
    if state.is_some_and(|s| {
        s.registered
            && !capture_only_journal
            && !(no_entries && s.last_outcome == OUTCOME_ROLLED_BACK)
    }) {
        return true;
    }
    let pending = state.is_some_and(|s| s.pending_removal);
    let removed = state.is_some_and(|s| s.removed_by_user);
    journal
        .is_some_and(|j| j.stage == Stage::Done && j.has_render_entries() && !pending && !removed)
}

/// Reconciliation of an interrupted registration journal (rev 4 R4-D41): inspect the actual
/// endpoint lists, never trusting the journal alone. Returns `(applied, redo, changed)` counts for
/// the log; the main registration flow re-evaluates every endpoint afresh, writes what is absent
/// and keeps CAS prior/written data for removal.
fn reconcile_register_journal(
    journal: &Journal,
    endpoints: &[EndpointSnapshot],
) -> (usize, usize, usize) {
    let mut applied = 0;
    let mut redo = 0;
    let mut changed = 0;
    for entry in &journal.endpoints {
        let Some(ep) = endpoints.iter().find(|ep| ep.guid == entry.guid) else {
            changed += 1;
            continue;
        };
        let Ok(current) = normalized_list(&ep.composite_efx) else {
            changed += 1;
            continue;
        };
        match current {
            Some(list) if list_contains_clsid(&list) => applied += 1,
            None if entry.composite_prior.is_none() => redo += 1,
            Some(list) if Some(&list) == entry.composite_prior.as_ref() => redo += 1,
            _ => changed += 1,
        }
    }
    (applied, redo, changed)
}

fn find_entry<'a>(journal: &'a Journal, guid: &str) -> Option<&'a EndpointEntry> {
    journal.endpoints.iter().find(|entry| entry.guid == guid)
}

fn set_entry(journal: &mut Journal, entry: EndpointEntry) {
    if let Some(slot) = journal.endpoints.iter_mut().find(|e| e.guid == entry.guid) {
        *slot = entry;
    } else {
        journal.endpoints.push(entry);
    }
}

fn restore_or_remove_entry(
    journal: &mut Journal,
    guid: &str,
    old_entry: Option<EndpointEntry>,
    current_entry: &EndpointEntry,
) {
    if let Some(old) = old_entry {
        set_entry(journal, old);
    } else if let Some(pos) = journal
        .endpoints
        .iter()
        .position(|e| e.guid == guid && e == current_entry)
    {
        journal.endpoints.remove(pos);
    } else if let Some(pos) = journal.endpoints.iter().position(|e| e.guid == guid) {
        journal.endpoints.remove(pos);
    }
}

/// The entries of `list` that are not ours, in their order.
fn foreign_entries(list: &[String]) -> Vec<String> {
    list.iter()
        .filter(|entry| !entry.eq_ignore_ascii_case(decide::CLSID))
        .cloned()
        .collect()
}

fn same_entries(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// What removal puts back where the composite list still is what we wrote: the prior list, unless
/// that would drop another program's effect. A `repair` of 1.2.0-1.2.2 that moved us back to the
/// front took over entries added since the registration into `composite_written` but left the
/// prior without them, so such a journal must not be followed to the letter: the foreign entries
/// of what we wrote win. The one list we wrote foreign entries into ourselves is the copy of the
/// vendor's single list (prior `None`), which goes as a whole.
fn restored_composite(entry: &EndpointEntry, fresh: &EndpointSnapshot) -> Option<Vec<String>> {
    let foreign = foreign_entries(&entry.composite_written);
    if foreign.is_empty() {
        return entry.composite_prior.clone();
    }
    match &entry.composite_prior {
        Some(prior) if same_entries(prior, &foreign) => Some(prior.clone()),
        Some(_) => Some(foreign),
        None => {
            // By length: the vendor may have changed its own single list since it was copied.
            let is_single_copy = matches!(
                normalized_list(&fresh.single_efx),
                Ok(Some(single)) if foreign_entries(&single).len() == foreign.len()
            );
            (!is_single_copy).then_some(foreign)
        }
    }
}

/// The journal entry for writing `plan` on the endpoint. `continues`: this run finishes the
/// registration `old_entry` is of, or puts it back in order; it is not a new one over a removal
/// that waited for a restart.
fn entry_from_plan(
    guid: &str,
    plan: &EligiblePlan,
    fresh: &EndpointSnapshot,
    old_entry: Option<EndpointEntry>,
    continues: bool,
    run_id: &str,
) -> EndpointEntry {
    if let Some(mut entry) = old_entry {
        // Existing ownership record: keep its earliest prior and creator where the list still
        // carries our CLSID or the prior matches; update the written list when we write again.
        if plan.needs_composite_write {
            if !plan.already_listed && !continues {
                // A removal waiting for a restart had taken our CLSID out and this run puts it
                // back, so a rollback of this run takes it out again. Gone without a removal (a
                // driver update cleared the list), it is still the registration set up before,
                // which a rollback keeps; and a write that an interrupted run announced and never
                // made stays that run's.
                entry.added_by = run_id.to_owned();
            }
            if entry.composite_prior == plan.composite_prior || plan.already_listed {
                // Only moved to the front: the prior stays. But if another program has changed
                // its entries since, the recorded prior no longer is what removal should leave.
                let foreign = foreign_entries(&plan.composite_planned);
                if plan.already_listed
                    && !same_entries(&foreign, &foreign_entries(&entry.composite_written))
                {
                    entry.composite_prior = (!foreign.is_empty()).then_some(foreign);
                }
                entry.composite_written = plan.composite_planned.clone();
            } else {
                // The list has other entries than when we registered (a driver update wrote its
                // own): removal goes back to those. Whose registration it is was settled above.
                entry.composite_prior = plan.composite_prior.clone();
                entry.composite_written = plan.composite_planned.clone();
            }
        }
        if plan.needs_modes_write {
            if entry.modes_written.is_none() {
                entry.modes_prior = plan.modes_prior.clone();
            }
            entry.modes_written = plan.modes_planned.clone();
        }
        if !fresh.context_key_present {
            entry.context_prior_existed = false;
        }
        entry.flow = "render".to_owned();
        entry.guid = guid.to_owned();
        entry.composite_key = PKEY_COMPOSITE_EFX.to_owned();
        entry.modes_key = PKEY_EFX_MODES_KEY.to_owned();
        entry
    } else {
        let (composite_prior, composite_written, modes_prior, modes_written, added_by) =
            if plan.already_listed {
                // Adopted registration already in the list (no journal): record the vendor list
                // without our CLSID as prior so CAS removal preserves vendor entries.
                let current = plan.composite_planned.clone();
                let without: Vec<String> = current
                    .iter()
                    .filter(|entry| !entry.eq_ignore_ascii_case(decide::CLSID))
                    .cloned()
                    .collect();
                let prior = (!without.is_empty()).then_some(without);
                let modes = match normalized_list(&fresh.efx_modes) {
                    Ok(list) => list,
                    Err(_) => plan.modes_prior.clone(),
                };
                (prior, current, modes, None, run_id.to_owned())
            } else {
                (
                    plan.composite_prior.clone(),
                    plan.composite_planned.clone(),
                    plan.modes_prior.clone(),
                    plan.modes_planned.clone(),
                    run_id.to_owned(),
                )
            };
        EndpointEntry {
            flow: "render".to_owned(),
            guid: guid.to_owned(),
            composite_key: PKEY_COMPOSITE_EFX.to_owned(),
            composite_prior,
            composite_written,
            modes_key: PKEY_EFX_MODES_KEY.to_owned(),
            modes_prior,
            modes_written,
            context_created: false,
            context_prior_existed: fresh.context_key_present,
            added_by,
        }
    }
}

fn adoption_entry(
    guid: &str,
    fresh: &EndpointSnapshot,
    composite_now: &[String],
    old_entry: Option<EndpointEntry>,
    run_id: &str,
) -> EndpointEntry {
    if let Some(mut entry) = old_entry {
        if !fresh.context_key_present {
            entry.context_prior_existed = false;
        }
        return entry;
    }
    let without: Vec<String> = composite_now
        .iter()
        .filter(|entry| !entry.eq_ignore_ascii_case(decide::CLSID))
        .cloned()
        .collect();
    let prior = (!without.is_empty()).then_some(without);
    let modes = normalized_list(&fresh.efx_modes).unwrap_or_default();
    EndpointEntry {
        flow: "render".to_owned(),
        guid: guid.to_owned(),
        composite_key: PKEY_COMPOSITE_EFX.to_owned(),
        composite_prior: prior,
        composite_written: composite_now.to_vec(),
        modes_key: PKEY_EFX_MODES_KEY.to_owned(),
        modes_prior: modes,
        modes_written: None,
        context_created: false,
        context_prior_existed: fresh.context_key_present,
        added_by: run_id.to_owned(),
    }
}

// -------------------------------------------------------------------------------------------------
// CAS helpers
// -------------------------------------------------------------------------------------------------

fn refresh_endpoint<O: Os>(
    os: &mut O,
    guid: &str,
) -> Result<Option<EndpointSnapshot>, &'static str> {
    os.read_endpoint(guid).map_err(|_| "endpoint_read")
}

fn revert_composite_write<O: Os>(os: &mut O, guid: &str, plan: &EligiblePlan) -> bool {
    let Ok(Some(fresh)) = os.read_endpoint(guid) else {
        return false;
    };
    let Ok(current) = normalized_list(&fresh.composite_efx) else {
        return false;
    };
    match current {
        Some(list) if list == plan.composite_planned => {
            let ok = match &plan.composite_prior {
                Some(prior) => os.set_composite(guid, prior).is_ok(),
                None => os.delete_composite(guid).is_ok(),
            };
            if !ok {
                return false;
            }
        }
        Some(list) if list_contains_clsid(&list) => {
            let filtered: Vec<String> = list
                .into_iter()
                .filter(|entry| !entry.eq_ignore_ascii_case(decide::CLSID))
                .collect();
            let ok = if filtered.is_empty() {
                os.delete_composite(guid).is_ok()
            } else {
                os.set_composite(guid, &filtered).is_ok()
            };
            if !ok {
                return false;
            }
        }
        Some(_) => {}
        None => {
            // An empty/absent value after a mismatched write: put the prior back (or delete the
            // empty value) so the revert is exact.
            let ok = match &plan.composite_prior {
                Some(prior) => os.set_composite(guid, prior).is_ok(),
                None => os.delete_composite(guid).is_ok(),
            };
            if !ok {
                return false;
            }
        }
    }
    // Verify our CLSID is absent after the revert.
    match os.read_endpoint(guid) {
        Ok(Some(after)) => match normalized_list(&after.composite_efx) {
            Ok(Some(list)) => !list_contains_clsid(&list),
            Ok(None) => true,
            Err(_) => false,
        },
        _ => false,
    }
}

fn revert_modes_write<O: Os>(os: &mut O, guid: &str, plan: &EligiblePlan) -> bool {
    let Some(planned) = &plan.modes_planned else {
        return true;
    };
    let Ok(Some(fresh)) = os.read_endpoint(guid) else {
        return false;
    };
    let Ok(current) = normalized_list(&fresh.efx_modes) else {
        return false;
    };
    if current.as_ref() == Some(planned) || (plan.modes_prior.is_none() && current.is_none()) {
        let ok = match &plan.modes_prior {
            Some(prior) => os.set_modes(guid, prior).is_ok(),
            None => os.delete_modes(guid).is_ok(),
        };
        if !ok {
            return false;
        }
    }
    match os.read_endpoint(guid) {
        Ok(Some(after)) => {
            normalized_list(&after.efx_modes).ok() == Some(plan.modes_prior.clone())
                && match (&plan.modes_prior, &after.efx_modes) {
                    (None, FxValue::Absent) => true,
                    (None, FxValue::Present(list)) if list.is_empty() => false,
                    _ => true,
                }
        }
        _ => false,
    }
}

fn revert_context_if_created<O: Os>(os: &mut O, guid: &str) -> bool {
    if os.delete_context_keys(guid).is_err() {
        return false;
    }
    match os.read_endpoint(guid) {
        Ok(Some(after)) => !after.context_key_present,
        Ok(None) => true,
        Err(_) => false,
    }
}

/// CAS-unhook one endpoint from its journal entry (phase 1 of removal, and total rollback of a
/// registration). Restores the prior value when the current list equals what we wrote
/// ([`restored_composite`]), or removes only our CLSID when another program has changed the list
/// since. Restores the modes list
/// only when we created it and it still equals what we wrote. Reads and verifies every step.
enum UnhookError {
    Read,
    Malformed,
    Write,
    Verify,
}

fn cas_unhook_entry<O: Os>(os: &mut O, entry: &EndpointEntry) -> Result<bool, UnhookError> {
    let fresh = match os.read_endpoint(&entry.guid) {
        Ok(Some(ep)) => ep,
        Ok(None) => return Ok(false),
        Err(_) => return Err(UnhookError::Read),
    };
    let mut changed = false;

    let composite_current =
        normalized_list(&fresh.composite_efx).map_err(|_| UnhookError::Malformed)?;
    if let Some(current) = &composite_current {
        let has_ours = list_contains_clsid(current);
        let mut target: Option<Option<Vec<String>>> = None;
        if *current == entry.composite_written {
            target = Some(restored_composite(entry, &fresh));
        } else if has_ours {
            let filtered: Vec<String> = current
                .iter()
                .filter(|e| !e.eq_ignore_ascii_case(decide::CLSID))
                .cloned()
                .collect();
            target = Some((!filtered.is_empty()).then_some(filtered));
        }
        if let Some(goal) = target {
            let result = match &goal {
                Some(values) => os.set_composite(&entry.guid, values),
                None => os.delete_composite(&entry.guid),
            };
            result.map_err(|_| UnhookError::Write)?;
            // Read back and compare the goal.
            let after = match os.read_endpoint(&entry.guid) {
                Ok(Some(ep)) => ep,
                Ok(None) => return Ok(true),
                Err(_) => return Err(UnhookError::Read),
            };
            let after_composite =
                normalized_list(&after.composite_efx).map_err(|_| UnhookError::Malformed)?;
            if after_composite != goal {
                return Err(UnhookError::Verify);
            }
            changed = true;
        }
    }

    if let Some(written_modes) = &entry.modes_written {
        let modes_current =
            normalized_list(&fresh.efx_modes).map_err(|_| UnhookError::Malformed)?;
        if modes_current.as_ref() == Some(written_modes) {
            let result = match &entry.modes_prior {
                Some(prior) => os.set_modes(&entry.guid, prior),
                None => os.delete_modes(&entry.guid),
            };
            result.map_err(|_| UnhookError::Write)?;
            let after = match os.read_endpoint(&entry.guid) {
                Ok(Some(ep)) => ep,
                Ok(None) => return Ok(true),
                Err(_) => return Err(UnhookError::Read),
            };
            let after_modes =
                normalized_list(&after.efx_modes).map_err(|_| UnhookError::Malformed)?;
            if after_modes != entry.modes_prior {
                return Err(UnhookError::Verify);
            }
            changed = true;
        }
    }
    Ok(changed)
}

fn unhook_error_code(error: &UnhookError) -> &'static str {
    match error {
        UnhookError::Read => "list_read",
        UnhookError::Malformed => "list_unreadable",
        UnhookError::Write => "unhook_write",
        UnhookError::Verify => "unhook_verify",
    }
}

/// Write or delete one FX list value: composite EFX goes through the existing
/// `set_composite`/`delete_composite` methods (the only list registration writes); the other
/// three use `set_fx_list`/`delete_fx_list`.
fn write_fx_list<O: Os>(
    os: &mut O,
    guid: &str,
    list: FxList,
    goal: Option<&[String]>,
) -> Result<(), OsError> {
    match (list, goal) {
        (FxList::CompositeEfx, Some(values)) => os.set_composite(guid, values),
        (FxList::CompositeEfx, None) => os.delete_composite(guid),
        (_, Some(values)) => os.set_fx_list(guid, list, values),
        (_, None) => os.delete_fx_list(guid, list),
    }
}

/// Bounded rescan cleanup of one endpoint (removal, SAC cleanup and the finalizer): remove only
/// CrossFX's compiled CLSID from ALL FOUR render effect lists (composite/single EFX and MFX),
/// preserving every foreign entry and its order, and read back each change. An unreadable or
/// malformed list anywhere fails closed BEFORE any write to that endpoint; the modes list is
/// never touched and no prior value is restored here (the journal's CAS does that).
fn rescan_clean_endpoint<O: Os>(os: &mut O, guid: &str) -> Result<bool, UnhookError> {
    let fresh = refresh_endpoint(os, guid).map_err(|_| UnhookError::Read)?;
    let Some(ep) = fresh else {
        return Ok(false);
    };
    // Validate all four lists first so a malformed value fails closed without partially cleaning
    // the endpoint.
    for list in FxList::ALL {
        normalized_list(list.value(&ep)).map_err(|_| UnhookError::Malformed)?;
    }
    let mut changed = false;
    for list in FxList::ALL {
        let fresh = refresh_endpoint(os, guid).map_err(|_| UnhookError::Read)?;
        let Some(ep) = fresh else {
            return Ok(changed);
        };
        let current = normalized_list(list.value(&ep)).map_err(|_| UnhookError::Malformed)?;
        let Some(current) = current else {
            continue;
        };
        if !list_contains_clsid(&current) {
            continue;
        }
        let filtered: Vec<String> = current
            .into_iter()
            .filter(|entry| !entry.eq_ignore_ascii_case(decide::CLSID))
            .collect();
        let goal = (!filtered.is_empty()).then_some(filtered);
        write_fx_list(os, guid, list, goal.as_deref()).map_err(|_| UnhookError::Write)?;
        let after = refresh_endpoint(os, guid).map_err(|_| UnhookError::Read)?;
        let Some(after) = after else {
            return Ok(true);
        };
        let after_list = normalized_list(list.value(&after)).map_err(|_| UnhookError::Malformed)?;
        if after_list != goal {
            return Err(UnhookError::Verify);
        }
        changed = true;
    }
    Ok(changed)
}

// -------------------------------------------------------------------------------------------------
// Registration failure rollback / state helpers
// -------------------------------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn write_state_fields<O: Os>(
    os: &mut O,
    host: &HostFacts,
    state_before: Option<&EngineState>,
    aud: AudiosrvStatus,
    now: u64,
    registered: bool,
    registered_by_run: Option<&str>,
    restart_pending: bool,
    pending_removal: bool,
    pending_remove_files: bool,
    removed_by_user: Option<bool>,
    last_outcome: &str,
    last_error: &str,
) -> Result<bool, OsError> {
    let base_identical = state_before.is_some_and(|s| {
        s.registered == registered
            && s.restart_pending == restart_pending
            && s.pending_removal == pending_removal
            && s.pending_remove_files == pending_remove_files
            && s.removed_by_user == removed_by_user.unwrap_or(s.removed_by_user)
            && s.last_outcome == last_outcome
            && s.last_error == last_error
            && s.removed_by_user == removed_by_user.unwrap_or(s.removed_by_user)
            && s.version == VERSION
            && s.audiosrv_pid == aud.pid
            && s.boot_id == host.boot_marker
            && registered_by_run.is_none_or(|run| s.registered_by == run || !registered)
    });
    if base_identical {
        return Ok(false);
    }
    let mut st = state_before
        .cloned()
        .unwrap_or_else(|| EngineState::fresh(VERSION, now, aud.pid, host.boot_marker));
    st.registered = registered;
    st.version = VERSION.to_owned();
    st.at = now;
    st.restart_pending = restart_pending;
    st.pending_removal = pending_removal;
    st.pending_remove_files = pending_remove_files;
    if let Some(flag) = removed_by_user {
        st.removed_by_user = flag;
    }
    st.audiosrv_pid = aud.pid;
    st.boot_id = host.boot_marker;
    st.last_outcome = last_outcome.to_owned();
    st.last_error = last_error.to_owned();
    if let Some(run) = registered_by_run {
        st.registered_by = run.to_owned();
    }
    os.write_state(&st)?;
    Ok(true)
}

/// Ensure `EngineState` exists for a no-op `register --from-installer` on a supported host:
/// `Registered = 0`, `LastOutcome = nothing`, `LastError` empty, `RemovedByUser` preserved.
/// An installer run means the APO files were just installed again, so a pending removal's
/// `PendingRemoveFiles` is cleared: its scheduled finalizer will still clean the registry/journal
/// and `EngineState` after the restart but must leave the reinstalled files in place.
fn ensure_state_noop<O: Os>(
    os: &mut O,
    host: &HostFacts,
    state_before: Option<&EngineState>,
) -> Result<bool, OsError> {
    let now = os.now_filetime();
    let aud = os.audiosrv_status()?;
    let already_ok = state_before.is_some_and(|s| {
        !s.registered
            && s.last_outcome == OUTCOME_NOTHING
            && s.last_error.is_empty()
            && !s.pending_remove_files
    });
    if already_ok {
        return Ok(false);
    }
    let mut st = state_before
        .cloned()
        .unwrap_or_else(|| EngineState::fresh(VERSION, now, aud.pid, host.boot_marker));
    st.registered = false;
    st.pending_remove_files = false;
    st.last_outcome = OUTCOME_NOTHING.to_owned();
    st.last_error.clear();
    st.at = now;
    st.version = VERSION.to_owned();
    st.audiosrv_pid = aud.pid;
    st.boot_id = host.boot_marker;
    // Preserve RemovedByUser, RegisteredBy, RestartPending, PendingRemoval, AudiosrvPid/BootId
    // meaning where the state existed; only a fresh one takes the defaults above.
    if state_before.is_none() {
        st.registered_by.clear();
        st.restart_pending = false;
        st.pending_removal = false;
        st.removed_by_user = false;
    }
    os.write_state(&st)?;
    Ok(true)
}

/// A pre-mutation read failure after `finalize_dll` already replaced a staged DLL (SEC-A8): record
/// the failed step in `EngineState` and persist `RestartPending = 1` when a DLL was replaced, so
/// the restart (and `.old` cleanup on the next successful restart) stays recoverable instead of
/// exiting 20 with no state.
fn register_early_failure<O: Os>(
    os: &mut O,
    host: &HostFacts,
    state_before: Option<&EngineState>,
    dll_replaced: bool,
    step: &'static str,
    error: &OsError,
) -> Report {
    let aud = os.audiosrv_status().unwrap_or_default();
    let now = os.now_filetime();
    let restart_pending = state_before.is_some_and(|s| s.restart_pending) || dll_replaced;
    let state_write = write_state_fields(
        os,
        host,
        state_before,
        aud,
        now,
        state_before.is_some_and(|s| s.registered),
        None,
        restart_pending,
        state_before.is_some_and(|s| s.pending_removal),
        false,
        None,
        OUTCOME_FAILED,
        step,
    );
    let restart_note = if dll_replaced {
        "the staged APO DLL was installed and a restart stays pending"
    } else {
        "nothing changed"
    };
    match state_write {
        Ok(_) => Report::new(
            Exit::Failed,
            format!("failed: {step} ({error}); {restart_note}"),
        ),
        Err(state_error) => Report::new(
            Exit::Failed,
            format!(
                "failed: {step} ({error}); EngineState write failed ({state_error}); {restart_note}"
            ),
        ),
    }
}

fn log_old_dll_cleanup<O: Os>(os: &mut O, dll: &std::path::Path, lines: &mut Vec<String>) {
    match os.remove_old_dll(dll) {
        Ok(true) => lines.push("removed the previous APO DLL (.old)".to_owned()),
        Ok(false) => {}
        Err(error) => {
            lines.push(format!(
                "could not remove the previous APO DLL (.old): {error}"
            ));
        }
    }
}

fn restore_prior_journal<O: Os>(
    os: &mut O,
    orig_journal: Option<&Journal>,
    journal_was_new: bool,
    current: Journal,
    last_error: &str,
) -> bool {
    if journal_was_new {
        let mut rolled = current;
        rolled.stage = Stage::RolledBack;
        rolled.endpoints.clear();
        rolled.com_written = false;
        rolled.com_prior = None;
        rolled.com_changed_by_run = None;
        rolled.com_added_by = None;
        rolled.dll_path.clear();
        let _ = last_error;
        os.write_journal(&rolled).is_ok()
    } else if let Some(orig) = orig_journal {
        let mut restored = orig.clone();
        restored.stage = Stage::RolledBack;
        os.write_journal(&restored).is_ok()
    } else {
        os.delete_journal().is_ok()
    }
}

fn rollback_com_if_owned<O: Os>(os: &mut O, journal: &Journal, run_id: &str) -> bool {
    if journal.com_changed_by_run.as_deref() == Some(run_id)
        || (journal.com_written && journal.com_added_by.as_deref() == Some(run_id))
    {
        let Some(prior) = &journal.com_prior else {
            return false;
        };
        if os.restore_com_state(prior).is_err() {
            return false;
        }
        match os.read_com_state() {
            Ok(current) => com_equals_prior(prior, &current),
            Err(_) => false,
        }
    } else {
        true
    }
}

fn collect_affected_guids(endpoints: &[EndpointSnapshot], journal: &Journal) -> Vec<String> {
    collect_affected_guids_opt(endpoints, Some(journal))
}

fn collect_affected_guids_opt(
    endpoints: &[EndpointSnapshot],
    journal: Option<&Journal>,
) -> Vec<String> {
    let mut out = endpoints_with_reference(endpoints);
    if let Some(journal) = journal {
        for entry in &journal.endpoints {
            if !out.contains(&entry.guid) {
                out.push(entry.guid.clone());
            }
        }
    }
    out
}

// -------------------------------------------------------------------------------------------------
// register / repair
// -------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegisterMode {
    Register,
    Repair,
}

/// Path E for explicit `register`/`repair`: render registration first with the restart decision
/// deferred, then the capture sync, then **one** combined Audiosrv restart decision covering both
/// (a capture write after a single render restart otherwise stayed unloaded until reboot, and a
/// render-already-set-up + capture-changed run never restarted). EngineState carries separate
/// `CaptureRestartPending`/`CaptureAudiosrvPid`/`CaptureBootId` keys so a capture pending add
/// never makes render falsely pending.
#[allow(clippy::too_many_lines)]
fn path_e_with_capture<O: Os>(
    os: &mut O,
    deadline: &Deadline<SystemClock>,
    options: &Options,
    mode: RegisterMode,
) -> Report {
    let mut render_options = options.clone();
    render_options.restart_audio = false;
    let mut report = register_explicit(os, deadline, &render_options, mode);
    if !matches!(report.exit, Exit::Changed | Exit::Nothing) {
        return report;
    }
    let host = match os.host_facts() {
        Ok(host) => host,
        Err(error) => return os_failure("host facts", &error),
    };
    let dll = decide::dll_path(&host.program_files);
    let dll_str = dll.to_string_lossy().into_owned();
    let cap = crate::capture::path_e(
        os,
        &host,
        &dll_str,
        options.record_id.as_deref(),
        crossfx_core::apo::MIC_APO,
        &options.setup.microphone,
    );
    report.lines.extend(cap.lines.clone());
    if cap.failed {
        report.exit = Exit::Failed;
    } else if cap.changed && report.exit == Exit::Nothing {
        report.exit = Exit::Changed;
    }
    let mut state = match os.read_state() {
        Ok(state) => state,
        Err(error) => return os_failure("EngineState read", &error),
    };
    let aud = os.audiosrv_status().unwrap_or_default();
    let mut state_changed = false;
    if let Some(existing) = state.as_mut()
        && (existing.capture_restart_pending
            || existing.capture_audiosrv_pid != 0
            || existing.capture_boot_id != 0)
        && !crate::capture::capture_restart_pending_active(
            existing.capture_restart_pending,
            existing.capture_audiosrv_pid,
            existing.capture_boot_id,
            aud.pid,
            &host,
        )
    {
        // A new Audiosrv instance or boot ends a capture pending add; clear the stale fields.
        existing.capture_restart_pending = false;
        existing.capture_audiosrv_pid = 0;
        existing.capture_boot_id = 0;
        state_changed = true;
    }
    if cap.needs_restart {
        let state = state.get_or_insert_with(|| {
            EngineState::fresh(VERSION, os.now_filetime(), aud.pid, host.boot_marker)
        });
        if !state.capture_restart_pending
            || state.capture_audiosrv_pid != aud.pid
            || state.capture_boot_id != host.boot_marker
        {
            state.capture_restart_pending = true;
            state.capture_audiosrv_pid = aud.pid;
            state.capture_boot_id = host.boot_marker;
            state_changed = true;
        }
    } else if !cap.registered
        && !cap.failed
        && let Some(state) = state.as_mut()
        && (state.capture_restart_pending
            || state.capture_audiosrv_pid != 0
            || state.capture_boot_id != 0)
    {
        state.capture_restart_pending = false;
        state.capture_audiosrv_pid = 0;
        state.capture_boot_id = 0;
        state_changed = true;
    }
    let restart_requested = options.restart_audio && !options.no_restart && !options.from_installer;
    let pending_any = state.as_ref().is_some_and(|state| {
        state.restart_pending
            || crate::capture::capture_restart_pending_active(
                state.capture_restart_pending,
                state.capture_audiosrv_pid,
                state.capture_boot_id,
                aud.pid,
                &host,
            )
    });
    let restart_due = restart_requested
        && pending_any
        && !cap.failed
        && matches!(report.exit, Exit::Changed | Exit::Nothing);
    let mut report_restart = false;
    if restart_due {
        let original_blocks = host.original_fxsound_installed || host.original_fxsound_running;
        let endpoints = os.list_endpoints().unwrap_or_default();
        let journal = match load_journal(os) {
            JournalLoad::Valid(journal) => Some(journal),
            _ => None,
        };
        let mut affected = endpoints_with_reference(&endpoints);
        if let Some(journal) = &journal {
            for entry in &journal.endpoints {
                // Capture endpoints are recording endpoints: an active render-session check on
                // their GUID would fail closed forever (no playback device with that id).
                if entry.flow != "capture" && !affected.contains(&entry.guid) {
                    affected.push(entry.guid.clone());
                }
            }
        }
        if !original_blocks && time_to_restart(deadline) && !os.active_render_sessions(&affected) {
            match os.restart_audiosrv() {
                Ok(status) => {
                    report_restart = true;
                    log_old_dll_cleanup(os, &dll, &mut report.lines);
                    report.lines.push(
                        "Audiosrv restarted; pending render/capture registrations are live now"
                            .to_owned(),
                    );
                    let now = os.now_filetime();
                    if let Some(state) = state.as_mut() {
                        state.restart_pending = false;
                        state.capture_restart_pending = false;
                        state.capture_audiosrv_pid = 0;
                        state.capture_boot_id = 0;
                        state.version = VERSION.to_owned();
                        state.at = now;
                        state.audiosrv_pid = status.pid;
                        state.boot_id = host.boot_marker;
                        state_changed = true;
                    }
                    if report.exit == Exit::Nothing {
                        report.exit = Exit::Changed;
                    }
                }
                Err(error) => {
                    report.exit = Exit::Failed;
                    report
                        .lines
                        .push(format!("failed: Audiosrv restart ({error})"));
                    if let Some(state) = state.as_mut() {
                        state.version = VERSION.to_owned();
                        state.at = os.now_filetime();
                        state.last_outcome = OUTCOME_PARTIAL.to_owned();
                        state.last_error = "audiosrv_restart".to_owned();
                        state.audiosrv_pid = aud.pid;
                        state.boot_id = host.boot_marker;
                        state_changed = true;
                    }
                }
            }
        }
    }
    if state_changed
        && let Some(state) = state.as_ref()
        && let Err(error) = os.write_state(state)
    {
        report.exit = Exit::Failed;
        report
            .lines
            .push(format!("failed: EngineState write ({error})"));
    }
    if report_restart
        && report.exit == Exit::Changed
        && !report.lines.iter().any(|l| l.contains("Audiosrv"))
    {
        report.lines.push("run complete".to_owned());
    }
    report
}

/// `register` (APO design rev 4 R4-D41): with `--from-installer` the installer table; without it
/// the app's explicit set-up (same as repair but refusing an unsupported host with exit 10).
#[must_use]
pub fn register<O: Os>(os: &mut O, deadline: &Deadline<SystemClock>, options: &Options) -> Report {
    if options.from_installer {
        let mut report = register_from_installer(os, deadline, options);
        if matches!(report.exit, Exit::Changed | Exit::Nothing)
            && let Ok(host) = os.host_facts()
        {
            let cap = crate::capture::refresh_capture_com_if_present(os, &host);
            report.lines.extend(cap.lines);
            if cap.failed {
                report.exit = Exit::Failed;
            }
        }
        report
    } else if options.capture_only {
        capture_only_path_e(os, deadline, options, RegisterMode::Register)
    } else {
        path_e_with_capture(os, deadline, options, RegisterMode::Register)
    }
}

/// `repair` (path E, «Восстановить» / «Запустить сейчас…»).
#[must_use]
pub fn repair<O: Os>(os: &mut O, deadline: &Deadline<SystemClock>, options: &Options) -> Report {
    if options.capture_only {
        capture_only_path_e(os, deadline, options, RegisterMode::Repair)
    } else {
        path_e_with_capture(os, deadline, options, RegisterMode::Repair)
    }
}

/// Path E for the microphone capture only (`register/repair --capture-only`, 1.2.1): performs
/// every register_explicit check (elevation/placement/lock through `begin_mutation`, host/SAC,
/// console SID, journal integrity, DLL finalization) and then only the capture sync; render COM,
/// lists and `EngineState.Registered` are never touched. An Audiosrv restart on `--restart-audio`
/// is gated on active recording sessions of the affected capture endpoints (and never on the
/// empty render fail-closed rule); only capture pending fields are cleared.
#[allow(clippy::too_many_lines)]
fn capture_only_path_e<O: Os>(
    os: &mut O,
    deadline: &Deadline<SystemClock>,
    options: &Options,
    mode: RegisterMode,
) -> Report {
    if let Err(report) = begin_mutation(os, deadline) {
        return report;
    }
    if let Err(report) = deadline_check(deadline, "capture-only begin") {
        return report;
    }
    let host = match os.host_facts() {
        Ok(host) => host,
        Err(error) => return os_failure("host facts", &error),
    };
    let win11 = is_windows_11(host.windows_build);
    let x64 = host.native_arch == NativeArch::X64;
    if !win11 || !x64 || host.sac_enforcing {
        return Report::new(
            Exit::Refused,
            "refused: the APO needs Windows 11 x64 without Smart App Control enforcing",
        );
    }
    if host.console_user_sid.is_none() {
        return Report::new(
            Exit::Refused,
            "refused: the active console user SID is unavailable (no fallback to IU); nothing changed",
        );
    }
    match load_journal(os) {
        JournalLoad::Absent | JournalLoad::Valid(_) => {}
        JournalLoad::Tampered => {
            return Report::new(
                Exit::JournalTampered,
                "refused: the journal is tampered or of an unknown format; nothing changed",
            );
        }
        JournalLoad::Error(error) => return os_failure("journal read", &error),
    }
    if let Err(error) = os.read_state() {
        return os_failure("EngineState read", &error);
    }
    let dll = decide::dll_path(&host.program_files);
    let dll_str = dll.to_string_lossy().into_owned();
    let dll_replaced = match os.finalize_dll(&dll) {
        Ok(finalize) if finalize.is_ok() => matches!(finalize, DllFinalize::Replaced),
        Ok(_) => {
            return Report::new(
                Exit::WrongArchOrDll,
                "refused: the APO DLL is missing or not built for this machine's architecture; nothing changed",
            );
        }
        Err(error) => return os_failure("DLL finalize", &error),
    };
    if let Err(report) = deadline_check(deadline, "capture-only sync") {
        return report;
    }
    let cap = crate::capture::path_e(
        os,
        &host,
        &dll_str,
        options.record_id.as_deref(),
        crossfx_core::apo::MIC_APO,
        &options.setup.microphone,
    );
    let mut report = Report::with_lines(
        if cap.failed {
            Exit::Failed
        } else if cap.changed {
            Exit::Changed
        } else {
            Exit::Nothing
        },
        cap.lines.clone(),
    );
    let mut state = match os.read_state() {
        Ok(state) => state,
        Err(error) => return os_failure("EngineState read", &error),
    };
    let aud = os.audiosrv_status().unwrap_or_default();
    let mut state_changed = false;
    if let Some(existing) = state.as_mut()
        && (existing.capture_restart_pending
            || existing.capture_audiosrv_pid != 0
            || existing.capture_boot_id != 0)
        && !crate::capture::capture_restart_pending_active(
            existing.capture_restart_pending,
            existing.capture_audiosrv_pid,
            existing.capture_boot_id,
            aud.pid,
            &host,
        )
    {
        existing.capture_restart_pending = false;
        existing.capture_audiosrv_pid = 0;
        existing.capture_boot_id = 0;
        state_changed = true;
    }
    if dll_replaced && report.exit == Exit::Nothing {
        report.exit = Exit::Changed;
        report
            .lines
            .push("capture-only: the staged APO DLL replaced the installed one".to_owned());
    }
    // The DLL is shared with the render APO. If the final DLL was replaced while a render
    // registration is present (state record, render journal entries or a listed render
    // endpoint), the old DLL may still be mapped in audiodg for playback: record the render
    // restart pending like path E does and let the restart gate below take the render side into
    // account.
    let render_registered = if dll_replaced {
        let state_registered = state.as_ref().is_some_and(|state| state.registered);
        let journal_render = match load_journal(os) {
            JournalLoad::Valid(journal) => journal.endpoints.iter().any(|e| e.flow != "capture"),
            JournalLoad::Absent => false,
            JournalLoad::Tampered | JournalLoad::Error(_) => true,
        };
        let endpoints_render = match os.list_endpoints() {
            Ok(endpoints) => any_endpoint_listed(&endpoints),
            Err(_) => true,
        };
        state_registered || journal_render || endpoints_render
    } else {
        false
    };
    let render_dll_pending = dll_replaced && render_registered;
    if render_dll_pending {
        let state = state.get_or_insert_with(|| {
            EngineState::fresh(VERSION, os.now_filetime(), aud.pid, host.boot_marker)
        });
        if !state.restart_pending
            || state.audiosrv_pid != aud.pid
            || state.boot_id != host.boot_marker
        {
            // Also over a flag left from an earlier boot: with that boot's marker this run's
            // real pending restart would read as long done.
            state.restart_pending = true;
            state.audiosrv_pid = aud.pid;
            state.boot_id = host.boot_marker;
            state_changed = true;
        }
    }
    let needs_restart = cap.needs_restart || (dll_replaced && cap.registered);
    if needs_restart {
        let state = state.get_or_insert_with(|| {
            EngineState::fresh(VERSION, os.now_filetime(), aud.pid, host.boot_marker)
        });
        if !state.capture_restart_pending
            || state.capture_audiosrv_pid != aud.pid
            || state.capture_boot_id != host.boot_marker
        {
            state.capture_restart_pending = true;
            state.capture_audiosrv_pid = aud.pid;
            state.capture_boot_id = host.boot_marker;
            state_changed = true;
        }
    } else if !cap.registered
        && !cap.failed
        && let Some(state) = state.as_mut()
        && (state.capture_restart_pending
            || state.capture_audiosrv_pid != 0
            || state.capture_boot_id != 0)
    {
        state.capture_restart_pending = false;
        state.capture_audiosrv_pid = 0;
        state.capture_boot_id = 0;
        state_changed = true;
    }
    let restart_requested = options.restart_audio && !options.no_restart;
    let capture_pending = state.as_ref().is_some_and(|state| {
        crate::capture::capture_restart_pending_active(
            state.capture_restart_pending,
            state.capture_audiosrv_pid,
            state.capture_boot_id,
            aud.pid,
            &host,
        )
    });
    let mut restart_performed = false;
    if restart_requested && (capture_pending || render_dll_pending) && !cap.failed {
        let original_blocks = host.original_fxsound_installed || host.original_fxsound_running;
        let mut affected: Vec<String> = Vec::new();
        if let JournalLoad::Valid(journal) = load_journal(os) {
            for entry in &journal.endpoints {
                if entry.flow == "capture" && !affected.contains(&entry.guid) {
                    affected.push(entry.guid.clone());
                }
            }
        }
        match os.list_capture_endpoints() {
            Ok(endpoints) => {
                for ep in &endpoints {
                    if crate::capture::capture_endpoint_listed(ep) && !affected.contains(&ep.guid) {
                        affected.push(ep.guid.clone());
                    }
                }
            }
            Err(_) => {
                // Unknown capture endpoints: fail closed and keep the pending registration.
                if let Some(state) = state.as_mut() {
                    state.last_error = "capture_endpoints".to_owned();
                    state.last_outcome = OUTCOME_PARTIAL.to_owned();
                    state_changed = true;
                }
                report.exit = Exit::Failed;
                report
                    .lines
                    .push("failed: capture endpoint enumeration for the restart".to_owned());
                if state_changed
                    && let Some(state) = state.as_ref()
                    && let Err(error) = os.write_state(state)
                {
                    report
                        .lines
                        .push(format!("failed: EngineState write ({error})"));
                }
                return report;
            }
        }
        // A blocked render session check (or an unknown list) only keeps the restart pending.
        let render_active = if render_dll_pending {
            match os.list_endpoints() {
                Ok(endpoints) => {
                    let mut guids = endpoints_with_reference(&endpoints);
                    if let JournalLoad::Valid(journal) = load_journal(os) {
                        for entry in &journal.endpoints {
                            if entry.flow != "capture" && !guids.contains(&entry.guid) {
                                guids.push(entry.guid.clone());
                            }
                        }
                    }
                    guids.is_empty() || os.active_render_sessions(&guids)
                }
                Err(_) => true,
            }
        } else {
            false
        };
        let active = !affected.is_empty() && os.active_capture_sessions(&affected);
        if !original_blocks && !active && !render_active && time_to_restart(deadline) {
            match os.restart_audiosrv() {
                Ok(status) => {
                    restart_performed = true;
                    log_old_dll_cleanup(os, &dll, &mut report.lines);
                    report.lines.push(if capture_pending && render_dll_pending {
                        "Audiosrv restarted; pending render and capture APOs are live now"
                            .to_owned()
                    } else if capture_pending {
                        "Audiosrv restarted; pending capture registration is live now".to_owned()
                    } else {
                        "Audiosrv restarted; the replaced APO DLL is live now".to_owned()
                    });
                    let now = os.now_filetime();
                    if let Some(state) = state.as_mut() {
                        state.capture_restart_pending = false;
                        state.capture_audiosrv_pid = 0;
                        state.capture_boot_id = 0;
                        // The restarted Audiosrv has loaded the render registration as well, so
                        // no render restart is pending any more, whoever asked for it and
                        // whenever; keeping an old flag next to the new boot marker would even
                        // revive one from before the last reboot. A pending removal still needs
                        // its own phase 2.
                        if !state.pending_removal {
                            state.restart_pending = false;
                        }
                        state.version = VERSION.to_owned();
                        state.at = now;
                        state.audiosrv_pid = status.pid;
                        state.boot_id = host.boot_marker;
                        state_changed = true;
                    }
                    if report.exit == Exit::Nothing {
                        report.exit = Exit::Changed;
                    }
                }
                Err(error) => {
                    report.exit = Exit::Failed;
                    report
                        .lines
                        .push(format!("failed: Audiosrv restart ({error})"));
                    if let Some(state) = state.as_mut() {
                        // `AudiosrvPid`/`BootId` stay: they say when the render restart became
                        // pending, and this run set them above if it was the one.
                        state.version = VERSION.to_owned();
                        state.at = os.now_filetime();
                        state.last_outcome = OUTCOME_PARTIAL.to_owned();
                        state.last_error = "audiosrv_restart".to_owned();
                        state_changed = true;
                    }
                }
            }
        }
    }
    let _ = mode;
    if state_changed
        && let Some(state) = state.as_ref()
        && let Err(error) = os.write_state(state)
    {
        report.exit = Exit::Failed;
        report
            .lines
            .push(format!("failed: EngineState write ({error})"));
    }
    if report.exit == Exit::Nothing && !restart_performed {
        report.lines.push(format!(
            "capture-only: {} ({})",
            Exit::Nothing.meaning(),
            "nothing changed"
        ));
    }
    report
}

/// Hidden SYSTEM verb `task-c`: capture registrations are removed by CAS once a cable carries the
/// microphone; reads the console user's `mic_apo_due` once; never adds, never restarts audio.
#[must_use]
pub fn task_c<O: Os>(os: &mut O, deadline: &Deadline<SystemClock>) -> Report {
    if let Err(report) = begin_mutation(os, deadline) {
        return report;
    }
    if let Err(report) = deadline_check(deadline, "task-c") {
        return report;
    }
    let out = crate::capture::task_c(os, crossfx_core::apo::MIC_APO);
    let exit = if out.failed {
        Exit::Failed
    } else if out.changed {
        Exit::Changed
    } else {
        Exit::Nothing
    };
    let mut report = Report::with_lines(exit, out.lines);
    if report.lines.is_empty() {
        report
            .lines
            .push(format!("{} ({})", exit.code(), exit.meaning()));
    }
    report
}

fn register_explicit<O: Os>(
    os: &mut O,
    deadline: &Deadline<SystemClock>,
    options: &Options,
    mode: RegisterMode,
) -> Report {
    if let Err(report) = begin_mutation(os, deadline) {
        return report;
    }
    let host = match os.host_facts() {
        Ok(host) => host,
        Err(error) => return os_failure("host facts", &error),
    };
    let win11 = is_windows_11(host.windows_build);
    let x64 = host.native_arch == NativeArch::X64;
    if !win11 || !x64 || host.sac_enforcing {
        return Report::new(
            Exit::Refused,
            "refused: the APO needs Windows 11 x64 without Smart App Control enforcing",
        );
    }
    if host.console_user_sid.is_none() {
        return Report::new(
            Exit::Refused,
            "refused: the active console user SID is unavailable (no fallback to IU); nothing changed",
        );
    }
    let journal = match load_journal(os) {
        JournalLoad::Absent => None,
        JournalLoad::Valid(journal) => Some(journal),
        JournalLoad::Tampered => {
            return Report::new(
                Exit::JournalTampered,
                "refused: the journal is tampered or of an unknown format; nothing changed",
            );
        }
        JournalLoad::Error(error) => return os_failure("journal read", &error),
    };
    let state_before = match os.read_state() {
        Ok(state) => state,
        Err(error) => return os_failure("EngineState read", &error),
    };
    // Before the endpoints are read for eligibility: an output with its enhancements off becomes
    // an eligible one by this.
    let output = match change_output(os, &options.setup.output) {
        Ok(output) => output,
        Err(report) => return report,
    };
    let endpoints = match os.list_endpoints() {
        Ok(endpoints) => endpoints,
        Err(error) => {
            if let Some((_, plan)) = &output {
                let _ = plan.undo(os);
            }
            return os_failure("endpoint enumeration", &error);
        }
    };
    let report = register_core(
        os,
        deadline,
        options,
        mode,
        host,
        state_before,
        journal,
        endpoints,
    );
    match output {
        Some((guid, plan)) => settle_output(os, report, &guid, &plan),
        None => report,
    }
}

/// The two switches of the output the app plays to (`--output-enhancements`,
/// `--output-exclusive`). The command line names no device: the app leaves the endpoint in the
/// console user's `apo_output_due`, and only a playback device on hardware is taken from there.
fn change_output<O: Os>(
    os: &mut O,
    request: &settings::Request,
) -> Result<Option<(String, settings::Plan)>, Report> {
    if request.is_empty() {
        return Ok(None);
    }
    let refused =
        |text: &str| Report::new(Exit::Refused, format!("refused: {text}; nothing changed"));
    let guid = os
        .read_apo_output_due()
        .as_deref()
        .and_then(crossfx_core::apo::canonical_endpoint_guid)
        .ok_or_else(|| refused("the output to change is not known"))?;
    let ep = os
        .read_endpoint(&guid)
        .map_err(|error| os_failure("output read", &error))?
        .ok_or_else(|| refused("the output to change is not there"))?;
    if !decide::is_hardware_output(&ep) {
        return Err(refused(
            "the output is not a device CrossFX's effect can use",
        ));
    }
    let plan = settings::load(os)
        .and_then(|record| settings::plan_output(os, &record, &ep.guid, request))
        .map_err(|error| os_failure("output settings", &error))?;
    if let Err(error) = plan.write_ahead(os).and_then(|()| plan.write_values(os)) {
        let _ = plan.undo(os);
        return Err(os_failure("output settings", &error));
    }
    Ok(Some((ep.guid, plan)))
}

/// After the registration: the output keeps its changed switches only if CrossFX's effect is on it
/// now. They were changed for the effect; without it they are the user's as they were.
fn settle_output<O: Os>(
    os: &mut O,
    mut report: Report,
    guid: &str,
    plan: &settings::Plan,
) -> Report {
    let listed = matches!(report.exit, Exit::Changed | Exit::Nothing)
        && matches!(os.read_endpoint(guid), Ok(Some(ep)) if endpoint_composite_has_clsid(&ep));
    if !listed {
        report.lines.push(match plan.undo(os) {
            Ok(()) => format!("output {guid}: not set up, so its settings are as they were"),
            Err(error) => format!("output {guid}: its settings could not be put back ({error})"),
        });
        if matches!(report.exit, Exit::Changed | Exit::Nothing) {
            report.exit = Exit::Failed;
        }
        return report;
    }
    if !plan.changes_anything() {
        return report;
    }
    report
        .lines
        .push(format!("output {guid}: settings changed as asked"));
    if report.exit == Exit::Nothing {
        report.exit = Exit::Changed;
    }
    if plan.needs_restart()
        && let Ok(Some(mut state)) = os.read_state()
        && !state.restart_pending
    {
        // The effect was registered already, but Windows built this output's graph without any.
        let aud = os.audiosrv_status().unwrap_or_default();
        state.restart_pending = true;
        state.audiosrv_pid = aud.pid;
        if let Ok(host) = os.host_facts() {
            state.boot_id = host.boot_marker;
        }
        if let Err(error) = os.write_state(&state) {
            report.exit = Exit::Failed;
            report
                .lines
                .push(format!("failed: EngineState write ({error})"));
        }
    }
    report
}

fn register_from_installer<O: Os>(
    os: &mut O,
    deadline: &Deadline<SystemClock>,
    options: &Options,
) -> Report {
    if let Err(report) = begin_mutation(os, deadline) {
        return report;
    }
    let host = match os.host_facts() {
        Ok(host) => host,
        Err(error) => return os_failure("host facts", &error),
    };
    let win11 = is_windows_11(host.windows_build);
    let x64 = host.native_arch == NativeArch::X64;
    if !win11 || !x64 {
        // Rev 4 R4-D41 / correction 5: the installer's no-op, exit 2, no writes.
        return Report::new(
            Exit::Nothing,
            "installer no-op: the APO needs Windows 11 x64; nothing changed",
        );
    }
    let journal = match load_journal(os) {
        JournalLoad::Absent => None,
        JournalLoad::Valid(journal) => Some(journal),
        JournalLoad::Tampered => {
            return Report::new(
                Exit::JournalTampered,
                "refused: the journal is tampered or of an unknown format; nothing changed",
            );
        }
        JournalLoad::Error(error) => return os_failure("journal read", &error),
    };
    let mut state_before = match os.read_state() {
        Ok(state) => state,
        Err(error) => return os_failure("EngineState read", &error),
    };
    // The files are installed again, however this run ends: the finalizer of an earlier uninstall
    // must not delete them after the restart. Written first, for many of the ways out below write
    // no state. A failed write is no reason to stop: the finalizer also looks for crossfx.exe.
    if let Some(state) = state_before.as_mut().filter(|s| s.pending_remove_files) {
        state.pending_remove_files = false;
        let _ = os.write_state(state);
    }
    let endpoints = match os.list_endpoints() {
        Ok(endpoints) => endpoints,
        Err(error) => return os_failure("endpoint enumeration", &error),
    };
    let existing = previous_registration(journal.as_ref(), state_before.as_ref(), &endpoints);
    if host.sac_enforcing {
        return sac_from_installer(
            os,
            deadline,
            &host,
            state_before,
            journal,
            &endpoints,
            existing,
        );
    }
    let saved_mode = crate::decide::SavedAudioMode::from_saved(os.saved_audio_mode());
    let pnp_fxsound = fxvad_driver_present(&endpoints);
    // MSI's deferred ApoRegister passes --run-start: read this run's driver outcome now, after the
    // deferred driver step and FxvadOutcomeEnsure have run, instead of an immediate property that
    // was computed before them (SEC-A1). Inno and tests pass --driver-outcome explicitly.
    let driver_outcome = match options.run_start {
        Some(run_start) => match os.fxvad_outcome() {
            Ok((outcome, time)) => resolve_driver_outcome(outcome, time, run_start),
            Err(error) => return os_failure("driver outcome read", &error),
        },
        None => options.driver_outcome,
    };
    let input = FromInstallerInput {
        win11,
        x64,
        sac: false,
        driver_outcome,
        pnp_fxsound_working: pnp_fxsound,
        existing_registration: existing,
        removed_by_user: state_before.as_ref().is_some_and(|s| s.removed_by_user),
        saved_mode,
        default_on: options.apo_default_on,
    };
    match decide_with_choice(input, options.apo) {
        FromInstallerAction::NoopUnsupported | FromInstallerAction::CleanupSac => {
            Report::new(Exit::Nothing, "installer no-op: nothing changed")
        }
        FromInstallerAction::NoopEnsureState => {
            if let Err(error) = ensure_state_noop(os, &host, state_before.as_ref()) {
                return os_failure("EngineState write", &error);
            }
            finalize_dll_for_capture(os, &host)
        }
        FromInstallerAction::NoopDeclined => {
            if let Err(error) = ensure_state_noop(os, &host, state_before.as_ref())
                .and_then(|_| record_declined(os))
            {
                return os_failure("EngineState write", &error);
            }
            finalize_dll_for_capture(os, &host)
        }
        FromInstallerAction::Register => {
            if host.console_user_sid.is_none() {
                return Report::new(
                    Exit::Refused,
                    "refused: the active console user SID is unavailable (no fallback to IU); nothing changed",
                );
            }
            register_core(
                os,
                deadline,
                options,
                RegisterMode::Register,
                host,
                state_before,
                journal,
                endpoints,
            )
        }
    }
}

/// The APO unticked in the installer is kept as the user's removal is (`RemovedByUser = 1`): no
/// later installer adds it by itself, and CrossFX does not remind of it. The state is there:
/// [`ensure_state_noop`] ran first.
fn record_declined<O: Os>(os: &mut O) -> Result<(), OsError> {
    match os.read_state()? {
        Some(mut state) if !state.removed_by_user => {
            state.removed_by_user = true;
            os.write_state(&state)
        }
        _ => Ok(()),
    }
}

/// The installer's no-op rows leave the render APO alone, but the installer has just staged a new
/// `crossfx_apo.dll.new`, and the microphone's APO lives in that same DLL: with a capture
/// registration the staged file is put in place here (nothing else would until the user's next
/// manual repair) and the capture restart is recorded. Audiosrv is not restarted and neither the
/// render nor the capture registration changes; a refused or failed replacement is reported and
/// leaves the old DLL loadable.
fn finalize_dll_for_capture<O: Os>(os: &mut O, host: &HostFacts) -> Report {
    let noop = "installer no-op: APO not registered";
    if !crate::capture::capture_registration_present(os) {
        return Report::new(Exit::Nothing, noop);
    }
    match os.finalize_dll(&decide::dll_path(&host.program_files)) {
        Ok(DllFinalize::Replaced) => {}
        Ok(finalize) if finalize.is_ok() => return Report::new(Exit::Nothing, noop),
        Ok(_) => {
            return Report::new(
                Exit::WrongArchOrDll,
                "refused: the APO DLL is missing or not built for this machine's architecture; the microphone registration is unchanged",
            );
        }
        Err(error) => return os_failure("DLL finalize", &error),
    }
    let mut state = match os.read_state() {
        Ok(state) => state,
        Err(error) => return os_failure("EngineState read", &error),
    };
    if let Err(error) = crate::capture::mark_capture_pending_for_replaced_dll(os, host, &mut state)
    {
        return os_failure("EngineState write", &error);
    }
    Report::new(
        Exit::Changed,
        "render APO not registered; replaced the APO DLL for the microphone, restart pending",
    )
}

/// `register --from-installer` under an enforcing Smart App Control, which blocks the DLL of both
/// APOs: the microphone's registration goes at once (its lists, COM class, context keys and task;
/// no Audiosrv restart), the render one through [`sac_cleanup`] when there is one. Neither may be
/// left pointing audio at a class that cannot load.
fn sac_from_installer<O: Os>(
    os: &mut O,
    deadline: &Deadline<SystemClock>,
    host: &HostFacts,
    mut state_before: Option<EngineState>,
    mut journal: Option<Journal>,
    endpoints: &[EndpointSnapshot],
    existing_render: bool,
) -> Report {
    let mut capture_lines: Vec<String> = Vec::new();
    let mut capture_failed = false;
    if crate::capture::capture_registration_present(os) {
        let cap = crate::capture::cleanup_for_removal(os, None, true);
        capture_failed = cap.failed;
        capture_lines = cap.lines;
        capture_lines.push(
            if cap.failed {
                "Smart App Control enforcing: the microphone registration could not be removed completely"
            } else {
                "Smart App Control enforcing: removed the microphone registration"
            }
            .to_owned(),
        );
        // The cleanup rewrote both records; the render cleanup must not write the old ones back.
        journal = match load_journal(os) {
            JournalLoad::Valid(journal) => Some(journal),
            JournalLoad::Absent => None,
            JournalLoad::Tampered | JournalLoad::Error(_) => {
                capture_lines.push("failed: the journal could not be read again".to_owned());
                return Report::with_lines(Exit::Failed, capture_lines);
            }
        };
        state_before = match os.read_state() {
            Ok(state) => state,
            Err(error) => return os_failure("EngineState read", &error),
        };
    }
    let mut report = if existing_render {
        // What was switched on an output for the effect goes back with it; what cannot be put
        // back now is the finalizer's.
        capture_lines.extend(settings::restore_outputs(os).1);
        sac_cleanup(
            os,
            deadline,
            host,
            state_before.as_ref(),
            journal,
            endpoints,
        )
    } else {
        Report::new(
            Exit::Nothing,
            "installer no-op: Smart App Control enforcing; the render APO is not registered",
        )
    };
    report.lines.extend(capture_lines);
    if capture_failed {
        report.exit = Exit::Failed;
    }
    report
}

/// SAC enforcing upgrade cleanup (`register --from-installer` with a previous registration):
/// two-phase unhook, phase 1 only (no restart), `EngineState Registered=0`, `LastOutcome=nothing`,
/// `LastError=smart_app_control`, `PendingRemoval=1`, exit 2 (correction 3).
fn sac_cleanup<O: Os>(
    os: &mut O,
    deadline: &Deadline<SystemClock>,
    host: &HostFacts,
    state_before: Option<&EngineState>,
    journal: Option<Journal>,
    endpoints: &[EndpointSnapshot],
) -> Report {
    if let Err(report) = deadline_check(deadline, "sac cleanup") {
        return report;
    }
    let now = os.now_filetime();
    let aud = os.audiosrv_status().unwrap_or_default();
    let mut journal_opt = journal;
    // Phase 1: CAS-unhook journal entries, then bounded rescan every render endpoint for our
    // CLSID in all four FX lists (always, regardless of the journal's stage: a Done or empty
    // journal must never wedge cleanup on an endpoint it does not cover — SEC-A7; foreign
    // CLSIDs stay untouched, unreadable lists fail closed).
    let mut failed = 0_usize;
    let mut last_error: Option<&'static str> = None;
    let mut changed_lists = false;
    if let Some(journal) = journal_opt.as_mut() {
        for entry in &journal.endpoints {
            match cas_unhook_entry(os, entry) {
                Ok(changed) => changed_lists |= changed,
                Err(error) => {
                    failed += 1;
                    last_error = Some(unhook_error_code(&error));
                }
            }
        }
    }
    for ep in endpoints {
        match rescan_clean_endpoint(os, &ep.guid) {
            Ok(changed) => changed_lists |= changed,
            Err(error) => {
                failed += 1;
                last_error = Some(unhook_error_code(&error));
            }
        }
    }
    let scan_endpoints = match os.list_endpoints() {
        Ok(list) => list,
        Err(_) => {
            return Report::new(Exit::Failed, "sac cleanup: endpoint rescan failed");
        }
    };
    let scan = scan_references(&scan_endpoints);
    if failed > 0 || !scan.is_clean() {
        let code = if scan.unreadable > 0 {
            "list_unreadable"
        } else if !scan.refs.is_empty() {
            "residue"
        } else {
            last_error.unwrap_or("unhook_write")
        };
        let _ = write_state_fields(
            os,
            host,
            state_before,
            aud,
            now,
            false,
            None,
            true,
            false,
            false,
            None,
            OUTCOME_FAILED,
            code,
        );
        return Report::new(
            Exit::Failed,
            format!(
                "sac cleanup: endpoint lists still hold the APO ({code}); COM and context keys kept"
            ),
        );
    }
    // Phase 2 is deferred (no restart): keep COM/context/journal, mark pending cleanup and the
    // SAC refusal in EngineState. Journal stage becomes Removing (not an active registration).
    if let Some(journal) = journal_opt.as_mut() {
        journal.stage = Stage::Removing;
        journal.run_id = state_before
            .map(|s| s.registered_by.clone())
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| journal.run_id.clone());
        if os.write_journal(journal).is_err() {
            return Report::new(Exit::Failed, "sac cleanup: journal write failed");
        }
    }
    let state_result = write_state_fields(
        os,
        host,
        state_before,
        aud,
        now,
        false,
        None,
        true,
        true,
        false,
        None,
        OUTCOME_NOTHING,
        "smart_app_control",
    );
    match state_result {
        Ok(_) => {
            if let Err(error) = os.schedule_finalize_task() {
                return Report::new(
                    Exit::Failed,
                    format!(
                        "sac cleanup: lists cleared (changed={changed_lists}) but the automatic finish could not be scheduled ({error}); after Windows restarts run crossfx-apo-setup.exe unhook --restart-audio"
                    ),
                );
            }
            Report::new(
                Exit::Nothing,
                format!(
                    "Smart App Control enforcing: registration lists cleared (changed={changed_lists}); COM and context keys wait for an Audiosrv restart"
                ),
            )
        }
        Err(error) => os_failure("EngineState write", &error),
    }
}

#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
fn register_core<O: Os>(
    os: &mut O,
    deadline: &Deadline<SystemClock>,
    options: &Options,
    mode: RegisterMode,
    host: HostFacts,
    mut state_before: Option<EngineState>,
    existing_journal: Option<Journal>,
    initial_endpoints: Vec<EndpointSnapshot>,
) -> Report {
    if let Err(report) = deadline_check(deadline, "dll") {
        return report;
    }
    let run_id = options.record_id.clone().unwrap_or_else(|| os.new_run_id());
    let dll = decide::dll_path(&host.program_files);
    let dll_str = dll.to_string_lossy().into_owned();
    let finalize = match os.finalize_dll(&dll) {
        Ok(result) => result,
        Err(error) => return os_failure("DLL finalize", &error),
    };
    if !finalize.is_ok() {
        return Report::new(
            Exit::WrongArchOrDll,
            "refused: the APO DLL is missing or not built for this machine's architecture; nothing changed",
        );
    }
    let Some(sid) = host.console_user_sid.clone() else {
        return Report::new(
            Exit::Refused,
            "refused: the active console user SID is unavailable; nothing changed",
        );
    };
    let dll_replaced = matches!(finalize, DllFinalize::Replaced);
    // The microphone's APO is in the same DLL, so its audio graphs hold the old file too. A failed
    // write here is not lost: `state_before` carries the marker into every later state write.
    let capture_dll_pending = dll_replaced
        && crate::capture::mark_capture_pending_for_replaced_dll(os, &host, &mut state_before)
            .unwrap_or(true);

    // Read-only facts needed both by the no-endpoint path and by the normal registration loop.
    // A failure after a staged DLL replacement records the failed state and RestartPending = 1
    // (SEC-A8 early-failure persistence) so the restart and `.old` cleanup remain recoverable.
    let current_com = match os.read_com_state() {
        Ok(state) => state,
        Err(error) => {
            return register_early_failure(
                os,
                &host,
                state_before.as_ref(),
                dll_replaced,
                "com_read",
                &error,
            );
        }
    };
    let aud = match os.audiosrv_status() {
        Ok(status) => status,
        Err(error) => {
            return register_early_failure(
                os,
                &host,
                state_before.as_ref(),
                dll_replaced,
                "audiosrv_status",
                &error,
            );
        }
    };
    // Is there any endpoint the registration loop could act on (eligible, or already listing our
    // CLSID for adoption/DACL renewal)? With none, nothing must be written to COM or a new
    // journal (SEC-A3): a fresh no-op writes/keeps EngineState `Registered=0`/`nothing` and exits
    // 2; an existing registration keeps its prior COM/journal/state facts (upgrade with endpoints
    // temporarily unavailable) except that a replaced DLL still needs its restart.
    let mut endpoint_work = false;
    for ep in &initial_endpoints {
        if endpoint_composite_has_clsid(ep) {
            endpoint_work = true;
            break;
        }
        if matches!(
            evaluate_endpoint(ep, &mut |cls| os.machine_clsid_registered(cls)),
            Verdict::Eligible(_)
        ) {
            endpoint_work = true;
            break;
        }
    }
    let journal_entries_exist = existing_journal
        .as_ref()
        .is_some_and(Journal::has_render_entries);
    let existing_registration = state_before.as_ref().is_some_and(|s| s.registered)
        || any_endpoint_listed(&initial_endpoints)
        || journal_entries_exist
        || com_present(&current_com);
    let replacement_needs_restart = dll_replaced
        && (state_before.as_ref().is_some_and(|s| s.registered)
            || any_endpoint_listed(&initial_endpoints)
            || journal_entries_exist);
    if !endpoint_work {
        if !existing_registration {
            // Fresh register/repair/from-installer with zero eligible endpoints: no COM, no new
            // journal record, no claim of registration.
            return match ensure_state_noop(os, &host, state_before.as_ref()) {
                Ok(_) if capture_dll_pending => Report::new(
                    Exit::Changed,
                    "no eligible playback endpoint; replaced the APO DLL for the microphone, restart pending",
                ),
                Ok(_) => Report::new(
                    Exit::Nothing,
                    if options.from_installer {
                        "installer no-op: no eligible endpoint; APO not registered"
                    } else {
                        "no eligible endpoint to register; nothing changed"
                    },
                ),
                Err(error) => os_failure("EngineState write", &error),
            };
        }
        if !dll_replaced {
            // Existing registration with no endpoint available: preserve COM, context keys,
            // journal ownership and EngineState exactly; nothing changed.
            return Report::new(
                Exit::Nothing,
                "existing registration kept; no endpoint available to repair; nothing changed",
            );
        }
        // Existing registration and a staged DLL replaced the final one: the old DLL may still be
        // mapped in audiodg, so this is a change that needs a restart (SEC-A8).
        let pending_before = state_before.as_ref().is_some_and(|s| s.restart_pending);
        let removed_before = state_before.as_ref().is_some_and(|s| s.removed_by_user);
        let restart_requested = options.restart_audio
            && !options.no_restart
            && !(mode == RegisterMode::Register && options.from_installer);
        let mut restart_performed = false;
        let mut restart_error: Option<&'static str> = None;
        let mut aud_after = aud;
        let mut lines: Vec<String> = Vec::new();
        if restart_requested {
            let original_blocks = host.original_fxsound_installed || host.original_fxsound_running;
            let affected_guids =
                collect_affected_guids_opt(&initial_endpoints, existing_journal.as_ref());
            if !original_blocks
                && time_to_restart(deadline)
                && !os.active_render_sessions(&affected_guids)
            {
                match os.restart_audiosrv() {
                    Ok(status) => {
                        restart_performed = true;
                        aud_after = status;
                    }
                    Err(_) => restart_error = Some("audiosrv_restart"),
                }
            }
        }
        if restart_performed {
            log_old_dll_cleanup(os, &dll, &mut lines);
        }
        let restart_pending = if restart_performed {
            false
        } else {
            pending_before || dll_replaced || removed_before
        };
        let outcome = if restart_error.is_some() {
            OUTCOME_PARTIAL
        } else {
            OUTCOME_REGISTERED
        };
        let error_final = restart_error.unwrap_or("");
        let now = os.now_filetime();
        let prior_registered = state_before.as_ref().map_or(
            any_endpoint_listed(&initial_endpoints)
                || journal_entries_exist
                || com_present(&current_com),
            |s| s.registered,
        );
        let prior_pending = state_before.as_ref().is_some_and(|s| s.pending_removal);
        let registered_by_this_run = if state_before.as_ref().is_none_or(|s| !s.registered) {
            Some(run_id.as_str())
        } else {
            None
        };
        if let Err(error) = write_state_fields(
            os,
            &host,
            state_before.as_ref(),
            aud_after,
            now,
            prior_registered,
            registered_by_this_run,
            restart_pending,
            prior_pending,
            false,
            None,
            outcome,
            error_final,
        ) {
            return os_failure("EngineState write", &error);
        }
        lines.push(format!(
            "replaced the APO DLL{} (run {}); existing registration kept",
            if restart_performed {
                ", Audiosrv restarted"
            } else if restart_pending {
                ", restart pending"
            } else {
                ""
            },
            run_id
        ));
        return Report::with_lines(
            if restart_error.is_some() {
                Exit::Failed
            } else {
                Exit::Changed
            },
            lines,
        );
    }

    let journal_was_new = existing_journal.is_none();
    let orig_journal = existing_journal.clone();
    let mut journal = existing_journal.unwrap_or_else(|| Journal {
        schema: JOURNAL_SCHEMA,
        version: VERSION.to_owned(),
        run_id: run_id.clone(),
        stage: Stage::Preparing,
        dll_path: dll_str.clone(),
        capture_com_written: false,
        capture_com_prior: None,
        capture_com_changed_by_run: None,
        com_written: false,
        com_prior: None,
        com_changed_by_run: None,
        com_added_by: None,
        engine_state_created_by: None,
        journal_created_by: run_id.clone(),
        endpoints: Vec::new(),
    });
    journal.run_id = run_id.clone();
    journal.version = VERSION.to_owned();
    journal.dll_path = dll_str.clone();
    journal.stage = match mode {
        RegisterMode::Register => Stage::Registering,
        RegisterMode::Repair => Stage::Repairing,
    };
    if state_before.is_none() {
        journal.engine_state_created_by = Some(run_id.clone());
    } else if journal_was_new {
        journal.engine_state_created_by = None;
    }
    let unfinished = orig_journal.as_ref().is_some_and(|j| {
        matches!(
            j.stage,
            Stage::Preparing | Stage::Registering | Stage::Repairing
        )
    });
    let mut lines: Vec<String> = Vec::new();
    if let Some(prev) = &orig_journal
        && prev.stage != Stage::Done
        && prev.stage != Stage::RolledBack
    {
        let (applied, redo, changed) = reconcile_register_journal(prev, &initial_endpoints);
        lines.push(format!(
            "recovery: interrupted {:?} reconciled from the registry: applied {applied}, redo {redo}, changed {changed}",
            prev.stage
        ));
    }

    // COM/AudioEngine first (before endpoint lists): write-ahead journal, write, read back.
    let desired_com = desired_com_state(&dll_str);
    let need_com_write = !com_matches(&current_com, &desired_com);
    let mut changed = dll_replaced;
    let mut journal_persisted = false;
    let failure_restart_pending = |before: &Option<EngineState>| {
        before.as_ref().is_some_and(|s| s.restart_pending) || replacement_needs_restart
    };
    // Only a registration that succeeds ends a removal pending from before and the user's
    // `RemovedByUser`; a failed one leaves both. `PendingRemoveFiles` ends with every state this
    // run writes: whoever runs a set-up has the APO files installed (again), so the finalizer must
    // not delete them. An installer's run has cleared it before anything could fail
    // (`register_from_installer`); for a run that ends before its first write, the finalizer
    // itself keeps the files of an installed CrossFX.
    let removal_pending_before = state_before.as_ref().is_some_and(|s| s.pending_removal);
    let write_journal_now =
        |os: &mut O, journal: &Journal, persisted: &mut bool| -> Result<(), OsError> {
            os.write_journal(journal)?;
            *persisted = true;
            Ok(())
        };
    if need_com_write {
        if journal.com_changed_by_run.as_deref() != Some(run_id.as_str()) {
            journal.com_prior = Some(current_com.clone());
            journal.com_changed_by_run = Some(run_id.clone());
        }
        if journal.com_added_by.is_none() {
            journal.com_added_by = Some(run_id.clone());
        }
        journal.com_written = true;
        if let Err(error) = write_journal_now(os, &journal, &mut journal_persisted) {
            let now_state = os.now_filetime();
            let _ = write_state_fields(
                os,
                &host,
                state_before.as_ref(),
                aud,
                now_state,
                state_before.as_ref().is_some_and(|s| s.registered),
                None,
                failure_restart_pending(&state_before),
                removal_pending_before,
                false,
                None,
                OUTCOME_FAILED,
                "journal_write",
            );
            return Report::new(
                Exit::Failed,
                format!("failed: the journal could not be written ({error}); nothing changed"),
            );
        }
        if let Err(error) = os.write_com(&dll_str) {
            let com_reverted = os.restore_com_state(&current_com).is_ok();
            let journal_reverted = restore_prior_journal(
                os,
                orig_journal.as_ref(),
                journal_was_new,
                journal.clone(),
                "com_write",
            );
            let now_state = os.now_filetime();
            let _ = write_state_fields(
                os,
                &host,
                state_before.as_ref(),
                aud,
                now_state,
                state_before.as_ref().is_some_and(|s| s.registered),
                None,
                failure_restart_pending(&state_before),
                removal_pending_before,
                false,
                None,
                if com_reverted && journal_reverted {
                    OUTCOME_FAILED
                } else {
                    OUTCOME_PARTIAL
                },
                if !com_reverted {
                    "com_rollback"
                } else {
                    "com_write"
                },
            );
            return Report::new(
                Exit::Failed,
                format!("failed: COM registration ({error}); reverted={com_reverted}"),
            );
        }
        let com_ok = matches!(os.read_com_state(), Ok(after) if com_matches(&after, &desired_com));
        if !com_ok {
            let com_reverted = os.restore_com_state(&current_com).is_ok();
            let _ = restore_prior_journal(
                os,
                orig_journal.as_ref(),
                journal_was_new,
                journal.clone(),
                "com_verify",
            );
            let now_state = os.now_filetime();
            let _ = write_state_fields(
                os,
                &host,
                state_before.as_ref(),
                aud,
                now_state,
                state_before.as_ref().is_some_and(|s| s.registered),
                None,
                failure_restart_pending(&state_before),
                removal_pending_before,
                false,
                None,
                OUTCOME_FAILED,
                if com_reverted {
                    "com_verify"
                } else {
                    "com_rollback"
                },
            );
            return Report::new(
                Exit::Failed,
                "failed: COM registration read-back differs; reverted",
            );
        }
        changed = true;
    }

    // Eligible endpoints, then listed-but-ineligible endpoints whose context DACL is renewed.
    let mut processed_guids: Vec<String> = Vec::new();
    let mut failed_endpoints = 0_usize;
    let mut last_error: Option<&'static str> = None;
    let mut successful_endpoints = 0_usize;
    let mut fatal_report: Option<Report> = None;

    for ep in &initial_endpoints {
        if processed_guids.contains(&ep.guid) {
            continue;
        }
        processed_guids.push(ep.guid.clone());
        if let Err(report) = deadline_check(deadline, "endpoint") {
            return report;
        }
        let fresh = match refresh_endpoint(os, &ep.guid) {
            Ok(Some(fresh)) => fresh,
            Ok(None) => continue,
            Err(code) => {
                failed_endpoints += 1;
                last_error = Some(code);
                continue;
            }
        };
        let verdict = evaluate_endpoint(&fresh, &mut |cls| os.machine_clsid_registered(cls));
        match verdict {
            Verdict::Eligible(plan) => {
                let old_entry = find_entry(&journal, &fresh.guid).cloned();
                let new_entry = entry_from_plan(
                    &fresh.guid,
                    &plan,
                    &fresh,
                    old_entry.clone(),
                    unfinished || !removal_pending_before,
                    &run_id,
                );
                let adopted_new_entry = old_entry.is_none();
                let needs_list_write = plan.needs_modes_write || plan.needs_composite_write;
                // An existing ownership entry with no list write and an existing context key
                // only renews the DACL in place: if the DACL already matches, not even the
                // journal is rewritten, so an idempotent `repair` is a true no-op (exit 2).
                let skip_writeahead = old_entry.is_some()
                    && !needs_list_write
                    && fresh.context_key_present
                    && !adopted_new_entry;
                if !skip_writeahead {
                    set_entry(&mut journal, new_entry.clone());
                    // Write-ahead before the context key or any list mutation of this endpoint.
                    if let Err(error) = write_journal_now(os, &journal, &mut journal_persisted) {
                        fatal_report = Some(Report::new(
                            Exit::Failed,
                            format!("failed: journal write before {} ({error})", fresh.guid),
                        ));
                        last_error = Some("journal_write");
                        break;
                    }
                }
                let context_result = os.ensure_context_keys(&fresh.guid, &sid);
                if skip_writeahead && matches!(&context_result, Ok(result) if !result.changed) {
                    // Nothing changed for this endpoint: no list write, DACL already exact.
                    successful_endpoints += 1;
                    continue;
                }
                let context = match context_result {
                    Ok(result) => result,
                    Err(_) => {
                        let created_now = !fresh.context_key_present;
                        let mut code = "context_key";
                        let reverted = !created_now || revert_context_if_created(os, &fresh.guid);
                        if !reverted {
                            code = "context_revert";
                        }
                        if !skip_writeahead {
                            if reverted {
                                restore_or_remove_entry(
                                    &mut journal,
                                    &fresh.guid,
                                    old_entry.clone(),
                                    &new_entry,
                                );
                            } else {
                                let mut kept = new_entry.clone();
                                kept.context_created = true;
                                kept.context_prior_existed = false;
                                set_entry(&mut journal, kept);
                            }
                            let _ = write_journal_now(os, &journal, &mut journal_persisted);
                        }
                        failed_endpoints += 1;
                        last_error = Some(code);
                        continue;
                    }
                };
                let created_now = !context.existed;
                let mut entry = new_entry.clone();
                entry.context_prior_existed = context.existed;
                entry.context_created = if created_now {
                    true
                } else {
                    old_entry.as_ref().is_some_and(|e| e.context_created)
                };
                set_entry(&mut journal, entry.clone());
                if skip_writeahead {
                    // The DACL was renewed on a complete endpoint: record the run in the journal.
                    if let Err(error) = write_journal_now(os, &journal, &mut journal_persisted) {
                        fatal_report = Some(Report::new(
                            Exit::Failed,
                            format!("failed: journal write after {} ({error})", fresh.guid),
                        ));
                        last_error = Some("journal_write");
                        break;
                    }
                }
                if context.changed {
                    changed = true;
                }
                let mut modes_written_now = false;
                let mut endpoint_failed: Option<&'static str> = None;

                if plan.needs_modes_write || plan.needs_composite_write {
                    // Re-read immediately before writing (CAS) and compare with the planned prior.
                    let cas = match refresh_endpoint(os, &fresh.guid) {
                        Ok(Some(ep)) => ep,
                        Ok(None) => {
                            endpoint_failed = Some("endpoint_gone");
                            let _ = refresh_endpoint(os, &fresh.guid);
                            EndpointSnapshot { ..fresh.clone() }
                        }
                        Err(code) => {
                            endpoint_failed = Some(code);
                            fresh.clone()
                        }
                    };
                    if endpoint_failed.is_none() {
                        let comp_now = normalized_list(&cas.composite_efx);
                        let modes_now = normalized_list(&cas.efx_modes);
                        let cas_ok = matches!(
                            (&comp_now, &modes_now),
                            (Ok(c), Ok(m)) if *c == plan.composite_prior && *m == plan.modes_prior
                        );
                        if !cas_ok {
                            endpoint_failed = Some("endpoint_cas");
                        }
                    }
                    if endpoint_failed.is_some() {
                        let mut ok = true;
                        if created_now {
                            ok = revert_context_if_created(os, &fresh.guid);
                        }
                        if ok {
                            restore_or_remove_entry(
                                &mut journal,
                                &fresh.guid,
                                old_entry.clone(),
                                &entry,
                            );
                        }
                        let _ = write_journal_now(os, &journal, &mut journal_persisted);
                        failed_endpoints += 1;
                        last_error = Some(endpoint_failed.unwrap_or("endpoint_cas"));
                        continue;
                    }

                    // Modes list first (only when absent/clean), then the composite list.
                    if plan.needs_modes_write {
                        let planned_modes = plan.modes_planned.clone().unwrap_or_default();
                        if os.set_modes(&fresh.guid, &planned_modes).is_err() {
                            endpoint_failed = Some("modes_write");
                        } else {
                            let readback = refresh_endpoint(os, &fresh.guid);
                            let ok = matches!(
                                readback,
                                Ok(Some(ep)) if matches!(normalized_list(&ep.efx_modes), Ok(Some(list)) if list == planned_modes)
                            );
                            if ok {
                                modes_written_now = true;
                            } else {
                                endpoint_failed = Some("modes_verify");
                            }
                        }
                        if endpoint_failed.is_some() {
                            let mut ok = revert_modes_write(os, &fresh.guid, &plan);
                            if created_now && !revert_context_if_created(os, &fresh.guid) {
                                ok = false;
                            }
                            if ok {
                                restore_or_remove_entry(
                                    &mut journal,
                                    &fresh.guid,
                                    old_entry.clone(),
                                    &entry,
                                );
                            }
                            let _ = write_journal_now(os, &journal, &mut journal_persisted);
                            failed_endpoints += 1;
                            last_error = Some(endpoint_failed.unwrap_or("modes_write"));
                            continue;
                        }
                    }
                    if plan.needs_composite_write {
                        let planned = plan.composite_planned.clone();
                        let write_ok = os.set_composite(&fresh.guid, &planned).is_ok();
                        if !write_ok {
                            endpoint_failed = Some("composite_write");
                        } else {
                            let readback = refresh_endpoint(os, &fresh.guid);
                            let ok = matches!(
                                readback,
                                Ok(Some(ep)) if matches!(normalized_list(&ep.composite_efx), Ok(Some(list)) if list == planned)
                            );
                            if !ok {
                                endpoint_failed = Some("composite_verify");
                            }
                        }
                        if endpoint_failed.is_some() {
                            let mut revert_ok = revert_composite_write(os, &fresh.guid, &plan);
                            if modes_written_now && !revert_modes_write(os, &fresh.guid, &plan) {
                                revert_ok = false;
                            }
                            if created_now && !revert_context_if_created(os, &fresh.guid) {
                                revert_ok = false;
                            }
                            if revert_ok {
                                restore_or_remove_entry(
                                    &mut journal,
                                    &fresh.guid,
                                    old_entry.clone(),
                                    &entry,
                                );
                            }
                            let _ = write_journal_now(os, &journal, &mut journal_persisted);
                            failed_endpoints += 1;
                            last_error = Some(if revert_ok {
                                endpoint_failed.unwrap_or("composite_write")
                            } else {
                                "endpoint_revert"
                            });
                            continue;
                        }
                    }
                }
                // Persist the endpoint's context flags after success (write-ahead already holds
                // the list plans); a journal failure here aborts and rolls back this run.
                if let Err(error) = write_journal_now(os, &journal, &mut journal_persisted) {
                    fatal_report = Some(Report::new(
                        Exit::Failed,
                        format!("failed: journal write after {} ({error})", fresh.guid),
                    ));
                    last_error = Some("journal_write");
                    break;
                }
                if plan.needs_modes_write
                    || plan.needs_composite_write
                    || context.changed
                    || adopted_new_entry
                {
                    changed = true;
                }
                successful_endpoints += 1;
            }
            Verdict::Ineligible { .. } => {
                // A listed endpoint that became ineligible is not re-registered and never has its
                // CLSID removed here (removal only by remove/unhook), but `repair` still renews
                // its context-key DACL for the active console user (correction 1).
                let Ok(Some(comp_current)) = normalized_list(&fresh.composite_efx) else {
                    continue;
                };
                if !list_contains_clsid(&comp_current) {
                    continue;
                }
                let old_entry = find_entry(&journal, &fresh.guid).cloned();
                let entry = adoption_entry(
                    &fresh.guid,
                    &fresh,
                    &comp_current,
                    old_entry.clone(),
                    &run_id,
                );
                let adopted_new_entry = old_entry.is_none();
                set_entry(&mut journal, entry.clone());
                if let Err(error) = write_journal_now(os, &journal, &mut journal_persisted) {
                    fatal_report = Some(Report::new(
                        Exit::Failed,
                        format!("failed: journal write before {} ({error})", fresh.guid),
                    ));
                    last_error = Some("journal_write");
                    break;
                }
                match os.ensure_context_keys(&fresh.guid, &sid) {
                    Ok(context) => {
                        let created_now = !context.existed;
                        let mut updated = entry;
                        updated.context_prior_existed = context.existed;
                        updated.context_created = if created_now {
                            true
                        } else {
                            old_entry.as_ref().is_some_and(|e| e.context_created)
                        };
                        set_entry(&mut journal, updated);
                        if context.changed {
                            changed = true;
                        }
                        if adopted_new_entry {
                            changed = true;
                        }
                        if write_journal_now(os, &journal, &mut journal_persisted).is_err() {
                            fatal_report = Some(Report::new(
                                Exit::Failed,
                                "failed: journal write after context verification",
                            ));
                            last_error = Some("journal_write");
                            break;
                        }
                    }
                    Err(_) => {
                        let created_now = !fresh.context_key_present;
                        let mut code = "context_key";
                        let reverted = !created_now || revert_context_if_created(os, &fresh.guid);
                        if !reverted {
                            code = "context_revert";
                            let mut kept = entry.clone();
                            kept.context_created = true;
                            kept.context_prior_existed = false;
                            set_entry(&mut journal, kept);
                        } else {
                            restore_or_remove_entry(&mut journal, &fresh.guid, old_entry, &entry);
                        }
                        let _ = write_journal_now(os, &journal, &mut journal_persisted);
                        failed_endpoints += 1;
                        last_error = Some(code);
                    }
                }
            }
        }
    }

    if fatal_report.is_some() {
        // Fatal mid-run (journal write failed): roll back this run's additions where possible and
        // leave the journal for the next run.
        return rollback_run_after_fatal(
            os,
            &host,
            state_before.as_ref(),
            orig_journal.as_ref(),
            journal_was_new,
            &journal,
            &run_id,
            last_error.unwrap_or("journal_write"),
            aud,
            replacement_needs_restart,
        );
    }

    if let Err(report) = deadline_check(deadline, "finalize") {
        return report;
    }
    let scan_endpoints = match os.list_endpoints() {
        Ok(list) => list,
        Err(error) => return os_failure("endpoint rescan", &error),
    };
    let registered_any = any_endpoint_listed(&scan_endpoints);
    let had_failures = failed_endpoints > 0 || last_error.is_some();
    if had_failures && !registered_any {
        return rollback_run_after_fatal(
            os,
            &host,
            state_before.as_ref(),
            orig_journal.as_ref(),
            journal_was_new,
            &journal,
            &run_id,
            last_error.unwrap_or("endpoint_failed"),
            aud,
            replacement_needs_restart,
        );
    }
    // Race after the eligibility precheck: the endpoint vanished or became ineligible before any
    // list was written. For a fresh registration roll COM and journal back instead of claiming
    // `Registered=1` with zero endpoints (SEC-A3).
    if !registered_any && !had_failures && !existing_registration {
        return rollback_run_after_fatal(
            os,
            &host,
            state_before.as_ref(),
            orig_journal.as_ref(),
            journal_was_new,
            &journal,
            &run_id,
            "no_endpoint",
            aud,
            false,
        );
    }

    // Keep only successful entries: failed ones already restored their old entry (or kept the
    // new one when their revert failed, in which case the CLSID is in the list and the rescan
    // sees it). Persist the finished journal as the ownership record — unless nothing changed
    // at all and an ownership journal was already there (an idempotent `repair` keeps it byte for
    // byte and exits 2).
    let interrupted_journal = orig_journal
        .as_ref()
        .is_some_and(|j| j.stage != Stage::Done);
    let persist_final_journal = journal_persisted
        || need_com_write
        || changed
        || orig_journal.is_none()
        || interrupted_journal;
    if persist_final_journal {
        journal.stage = Stage::Done;
        if os.write_journal(&journal).is_err() {
            return Report::new(Exit::Failed, "failed: final journal write failed");
        }
    }
    let _ = successful_endpoints;

    let pending_before = state_before.as_ref().is_some_and(|s| s.restart_pending);
    let removed_before = state_before.as_ref().is_some_and(|s| s.removed_by_user);
    let partial = had_failures;
    // SEC-6 / correction 4: `register --from-installer` never restarts Audiosrv (installers pass
    // no confirmation); `--no-restart` always wins; default is no restart.
    let restart_requested = options.restart_audio
        && !options.no_restart
        && !(mode == RegisterMode::Register && options.from_installer);
    let will_try_restart =
        restart_requested && (changed || pending_before || partial || removed_before);
    let affected_guids = collect_affected_guids(&scan_endpoints, &journal);
    let mut restart_performed = false;
    let mut restart_error: Option<&'static str> = None;
    let mut aud_after = aud;
    if will_try_restart {
        let original_blocks = host.original_fxsound_installed || host.original_fxsound_running;
        if !original_blocks
            && time_to_restart(deadline)
            && !os.active_render_sessions(&affected_guids)
        {
            match os.restart_audiosrv() {
                Ok(status) => {
                    restart_performed = true;
                    aud_after = status;
                }
                Err(_) => restart_error = Some("audiosrv_restart"),
            }
        }
    }
    if restart_performed {
        log_old_dll_cleanup(os, &dll, &mut lines);
    }
    let restart_pending = if restart_performed {
        false
    } else if changed || pending_before || partial || removed_before {
        true
    } else {
        state_before.as_ref().is_some_and(|s| s.restart_pending)
    };
    let outcome = if partial || restart_error.is_some() {
        OUTCOME_PARTIAL
    } else {
        OUTCOME_REGISTERED
    };
    let error_final = restart_error
        .or(if partial { last_error } else { None })
        .unwrap_or("");
    let now = os.now_filetime();
    let registered_by_this_run =
        if changed || restart_performed || state_before.as_ref().is_none_or(|s| !s.registered) {
            Some(run_id.as_str())
        } else {
            None
        };
    let state_write = write_state_fields(
        os,
        &host,
        state_before.as_ref(),
        aud_after,
        now,
        true,
        registered_by_this_run,
        restart_pending,
        false,
        false,
        Some(false),
        outcome,
        error_final,
    );
    match state_write {
        Ok(_) => {}
        Err(error) => return os_failure("EngineState write", &error),
    }
    let requested_but_pending = restart_requested
        && (changed || pending_before || partial || removed_before)
        && !restart_performed
        && restart_error.is_none();
    let mut exit = if partial || restart_error.is_some() {
        Exit::Failed
    } else if changed
        || restart_performed
        || requested_but_pending
        || removed_before
        || state_before.is_none()
    {
        Exit::Changed
    } else {
        Exit::Nothing
    };
    if options.from_installer
        && exit == Exit::Changed
        && !changed
        && state_before.is_some()
        && !removed_before
    {
        exit = Exit::Nothing;
    }
    lines.push(format!(
        "{} (run {}{}{})",
        match exit {
            Exit::Changed => "registered/repaired",
            Exit::Nothing => "already registered; nothing changed",
            Exit::Failed => "partially registered; good endpoints kept",
            _ => "done",
        },
        run_id,
        if restart_performed {
            ", Audiosrv restarted"
        } else {
            ""
        },
        if error_final.is_empty() {
            String::new()
        } else {
            format!(", error {error_final}")
        }
    ));
    Report::with_lines(exit, lines)
}

#[allow(clippy::too_many_arguments)]
fn rollback_run_after_fatal<O: Os>(
    os: &mut O,
    host: &HostFacts,
    state_before: Option<&EngineState>,
    orig_journal: Option<&Journal>,
    journal_was_new: bool,
    journal: &Journal,
    run_id: &str,
    last_error: &str,
    aud: AudiosrvStatus,
    replacement_pending: bool,
) -> Report {
    let mut all_reverted = true;
    let orig_entries: BTreeMap<&str, &EndpointEntry> = orig_journal
        .map(|j| j.endpoints.iter().map(|e| (e.guid.as_str(), e)).collect())
        .unwrap_or_default();
    for entry in &journal.endpoints {
        let same_as_orig = orig_entries
            .get(entry.guid.as_str())
            .is_some_and(|old| *old == entry);
        if same_as_orig {
            continue;
        }
        match cas_unhook_entry(os, entry) {
            Ok(_) => {}
            Err(_) => all_reverted = false,
        }
        if entry.context_created
            && !entry.context_prior_existed
            && entry.added_by == run_id
            && os.delete_context_keys(&entry.guid).is_err()
        {
            all_reverted = false;
        }
    }
    let com_reverted = rollback_com_if_owned(os, journal, run_id);
    if !com_reverted {
        all_reverted = false;
    }
    let mut rolled = journal.clone();
    rolled.stage = Stage::RolledBack;
    if all_reverted {
        if journal_was_new || orig_journal.is_none() {
            rolled.endpoints.clear();
            rolled.com_written = false;
            rolled.com_prior = None;
            rolled.com_changed_by_run = None;
            rolled.com_added_by = None;
            rolled.dll_path.clear();
        } else if let Some(orig) = orig_journal {
            rolled = orig.clone();
            rolled.stage = Stage::RolledBack;
        }
        let _ = os.write_journal(&rolled);
    } else {
        let _ = os.write_journal(&rolled);
    }
    let now = os.now_filetime();
    let outcome = if all_reverted {
        OUTCOME_FAILED
    } else {
        OUTCOME_PARTIAL
    };
    let error_code = if all_reverted {
        last_error
    } else {
        "rollback_incomplete"
    };
    let _ = write_state_fields(
        os,
        host,
        state_before,
        aud,
        now,
        false,
        None,
        state_before.is_some_and(|s| s.restart_pending) || replacement_pending,
        // A removal this run did not undo is still pending (its scheduled finalizer looks at
        // this flag, and only it clears COM, the context keys and the journal), and a user's
        // removal still stands for the next installer. The files are wanted again.
        state_before.is_some_and(|s| s.pending_removal),
        false,
        None,
        outcome,
        error_code,
    );
    Report::new(
        Exit::Failed,
        format!(
            "failed ({error_code}); rollback {} (journal kept for the next run)",
            if all_reverted {
                "complete"
            } else {
                "incomplete"
            }
        ),
    )
}

// -------------------------------------------------------------------------------------------------
// remove / unhook
// -------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemovalVerb {
    Remove,
    Unhook,
}

/// `remove` («Удалить APO…»): two-phase removal; phase 2 only after a successful Audiosrv restart
/// on a user-confirmed `--restart-audio` run (or when no endpoint was involved); otherwise
/// `PendingRemoval = 1` and `RemovedByUser = 1` with exit 0. May create `EngineState` to record
/// `RemovedByUser = 1` (correction 4).
#[must_use]
pub fn remove<O: Os>(os: &mut O, deadline: &Deadline<SystemClock>, options: &Options) -> Report {
    if let Err(report) = begin_mutation(os, deadline) {
        return report;
    }
    if options.capture_only {
        // 1.2.1: the Audio input tab removes only the capture registration; render stays.
        let cap = crate::capture::cleanup_for_removal(os, None, true);
        let mut report = Report::with_lines(
            if cap.failed {
                Exit::Failed
            } else if cap.changed {
                Exit::Changed
            } else {
                Exit::Nothing
            },
            cap.lines.clone(),
        );
        if report.exit == Exit::Nothing {
            report
                .lines
                .push("capture-only: nothing to remove".to_owned());
        }
        return report;
    }
    if options.render_only {
        // 1.2.1: the Audio output tab removes only the render registration; capture stays.
        let mut report = with_outputs_restored(os, |os| {
            removal(os, deadline, options, RemovalVerb::Remove, true, true)
        });
        // The capture cleanup says it in the runs that have one.
        if settings::damaged(os) {
            report.lines.push(settings::UNREADABLE.to_owned());
        }
        return report;
    }
    let cap = crate::capture::cleanup_for_removal(os, None, true);
    if cap.failed {
        return Report::with_lines(
            Exit::Failed,
            [format!("failed: capture cleanup: {}", cap.lines.join("; "))].to_vec(),
        );
    }
    let mut report = with_outputs_restored(os, |os| {
        removal(os, deadline, options, RemovalVerb::Remove, true, false)
    });
    report.lines.extend(cap.lines);
    if cap.changed && report.exit == Exit::Nothing {
        report.exit = Exit::Changed;
    }
    report
}

/// `EngineState.LastError` of a removal that could not put an output's Windows switches back.
const OUTPUT_SETTINGS: &str = "output_settings";

/// A removal of the playback effect, with the outputs' changed switches given back first. A switch
/// that cannot be given back does not keep the effect in place; the run then reports the failure,
/// also when the removal itself only waits for Windows to restart: "pending" would promise that the
/// rest finishes by itself. The record stays, and so does a pending removal: the next `remove` or
/// `unhook` tries again, and so does the finalizer.
fn with_outputs_restored<O: Os>(os: &mut O, removal: impl FnOnce(&mut O) -> Report) -> Report {
    let (changed, lines) = settings::restore_outputs(os);
    let mut report = removal(os);
    if lines.is_empty() {
        if changed && report.exit == Exit::Nothing {
            report.exit = Exit::Changed;
        }
        return report;
    }
    report.lines.extend(lines);
    if matches!(
        report.exit,
        Exit::Changed | Exit::Nothing | Exit::PendingRemoval
    ) {
        report.lines.push(format!(
            "failed: CrossFX's effect is taken out{}, but a Windows setting it changed on an output \
             could not be put back; it is still on record, and the next removal tries again",
            if report.exit == Exit::PendingRemoval {
                " (the rest of it goes after Windows restarts)"
            } else {
                ""
            }
        ));
        report.exit = Exit::Failed;
        if let Ok(Some(state)) = os.read_state() {
            let now = os.now_filetime();
            let _ = record_finalizer_failure(os, &state, OUTPUT_SETTINGS, now);
        }
    }
    report
}

/// `unhook`: full removal (installers' uninstall, or `--restart-audio`; deletes `EngineState` on
/// success and never sets `RemovedByUser`), or `--record-id` rollback of only that run's adds.
#[must_use]
pub fn unhook<O: Os>(os: &mut O, deadline: &Deadline<SystemClock>, options: &Options) -> Report {
    if let Err(report) = begin_mutation(os, deadline) {
        return report;
    }
    let cap = crate::capture::cleanup_for_removal(
        os,
        options.record_id.as_deref(),
        options.record_id.is_none(),
    );
    if cap.failed {
        return Report::with_lines(
            Exit::Failed,
            [format!("failed: capture cleanup: {}", cap.lines.join("; "))].to_vec(),
        );
    }
    let mut report = if options.record_id.is_some() {
        // A rollback of one run: the switches belong to `repair`, which no installer runs.
        removal(os, deadline, options, RemovalVerb::Unhook, true, false)
    } else {
        with_outputs_restored(os, |os| {
            removal(os, deadline, options, RemovalVerb::Unhook, true, false)
        })
    };
    report.lines.extend(cap.lines);
    if cap.changed && report.exit == Exit::Nothing {
        report.exit = Exit::Changed;
    }
    report
}

/// The pending-removal state write shared by remove/unhook (phase 1 cleared the lists, phase 2 is
/// deferred). For `remove` `RemovedByUser = 1`; for `unhook` `RemovedByUser` is preserved, never
/// set (correction 2, correction 4).
#[allow(clippy::too_many_arguments)]
fn write_pending_state<O: Os>(
    os: &mut O,
    host: &HostFacts,
    state_before: Option<&EngineState>,
    aud: AudiosrvStatus,
    now: u64,
    verb: RemovalVerb,
    last_error: &str,
    registered: bool,
    remove_files: bool,
) -> Result<(), OsError> {
    let removed = match verb {
        RemovalVerb::Remove => Some(true),
        RemovalVerb::Unhook => None,
    };
    let existing = state_before
        .cloned()
        .unwrap_or_else(|| EngineState::fresh(VERSION, now, aud.pid, host.boot_marker));
    let mut st = existing;
    st.registered = registered;
    st.version = VERSION.to_owned();
    st.at = now;
    st.restart_pending = true;
    st.pending_removal = true;
    st.pending_remove_files = remove_files;
    if let Some(flag) = removed {
        st.removed_by_user = flag;
    }
    st.audiosrv_pid = aud.pid;
    st.boot_id = host.boot_marker;
    st.last_outcome = OUTCOME_PENDING_REMOVAL.to_owned();
    st.last_error = last_error.to_owned();
    os.write_state(&st)
}

#[allow(clippy::too_many_lines)]
fn removal<O: Os>(
    os: &mut O,
    deadline: &Deadline<SystemClock>,
    options: &Options,
    verb: RemovalVerb,
    begun: bool,
    render_only: bool,
) -> Report {
    if !begun && let Err(report) = begin_mutation(os, deadline) {
        return report;
    }
    let host = match os.host_facts() {
        Ok(host) => host,
        Err(error) => return os_failure("host facts", &error),
    };
    let journal_load = load_journal(os);
    let rollback_id = match verb {
        RemovalVerb::Unhook => options.record_id.clone(),
        RemovalVerb::Remove => None,
    };
    if let Some(run_id) = rollback_id {
        return rollback_record(os, deadline, &host, options, journal_load, &run_id);
    }

    let (journal, tampered) = match journal_load {
        JournalLoad::Absent => (None, false),
        JournalLoad::Valid(journal) => (Some(journal), false),
        JournalLoad::Tampered if render_only => {
            return Report::new(
                Exit::JournalTampered,
                "refused: the journal is tampered or of an unknown format; nothing changed",
            );
        }
        JournalLoad::Tampered => (None, true),
        JournalLoad::Error(error) => return os_failure("journal read", &error),
    };
    let state_before = match os.read_state() {
        Ok(state) => state,
        Err(error) => return os_failure("EngineState read", &error),
    };
    let initial_endpoints = match os.list_endpoints() {
        Ok(list) => list,
        Err(error) => return os_failure("endpoint enumeration", &error),
    };
    let now = os.now_filetime();
    let aud = match os.audiosrv_status() {
        Ok(status) => status,
        Err(error) => return os_failure("Audiosrv status", &error),
    };
    let had_refs_initially = initial_endpoints.iter().any(endpoint_or_any_reference);
    let initial_com = match os.read_com_state() {
        Ok(com) => com,
        Err(error) => return os_failure("COM read", &error),
    };
    let pending_before = state_before
        .as_ref()
        .is_some_and(|s| s.pending_removal || s.last_outcome == OUTCOME_PENDING_REMOVAL);
    let journal_entries_nonempty = journal.as_ref().is_some_and(|j| {
        j.endpoints
            .iter()
            .any(|entry| !render_only || entry.flow != "capture")
    });

    // ---- Phase 1: CAS-unhook endpoint lists, then prove zero references remain ----
    let mut changed_lists = false;
    let mut failed = 0_usize;
    let mut last_error: Option<&'static str> = None;
    let mut journal_for_phase1 = journal.clone();
    if let Some(j) = journal_for_phase1.as_mut() {
        if j.stage != Stage::Done {
            // An interrupted registration/removal is reconciled by the actual CAS below.
            let _ = reconcile_register_journal(j, &initial_endpoints);
        }
        j.stage = match verb {
            RemovalVerb::Remove => Stage::Removing,
            RemovalVerb::Unhook => Stage::Unhooking,
        };
        for entry in &j.endpoints {
            if render_only && entry.flow == "capture" {
                continue;
            }
            match cas_unhook_entry(os, entry) {
                Ok(changed) => changed_lists |= changed,
                Err(error) => {
                    failed += 1;
                    last_error = Some(unhook_error_code(&error));
                }
            }
        }
    }
    // Bounded rescan cleanup of ALL FOUR FX lists (composite/single EFX and MFX) on every render
    // endpoint: removes only our compiled CLSID (tampered/stray entries included), keeps foreign
    // entries, and fails closed on unreadable values. Journal CAS above restored covered composite
    // lists/modes; this pass catches anything outside the journal or in lists registration never
    // writes.
    for ep in &initial_endpoints {
        match rescan_clean_endpoint(os, &ep.guid) {
            Ok(changed) => changed_lists |= changed,
            Err(error) => {
                failed += 1;
                last_error = Some(unhook_error_code(&error));
            }
        }
    }
    if let Err(report) = deadline_check(deadline, "rescan") {
        return report;
    }
    let after_phase1 = match os.list_endpoints() {
        Ok(list) => list,
        Err(_) => {
            let _ = write_removal_failure_state(
                os,
                &host,
                state_before.as_ref(),
                aud,
                now,
                verb,
                "scan_failed",
            );
            return Report::new(
                Exit::Failed,
                "failed: endpoint rescan failed after unhook; COM, context keys and journal kept",
            );
        }
    };
    let scan = scan_references(&after_phase1);
    if failed > 0 || !scan.is_clean() {
        let code = if scan.unreadable > 0 {
            "list_unreadable"
        } else if !scan.refs.is_empty() {
            "residue"
        } else {
            last_error.unwrap_or("unhook_write")
        };
        let _ = write_removal_failure_state(os, &host, state_before.as_ref(), aud, now, verb, code);
        return Report::new(
            Exit::Failed,
            format!(
                "failed: endpoint lists still hold the APO or could not be verified ({code}); COM, context keys and journal kept"
            ),
        );
    }

    // ---- Phase 2 gating ----
    let affected = journal_entries_nonempty
        || had_refs_initially
        || changed_lists
        || pending_before
        || tampered;
    let restart_requested = options.restart_audio && !options.no_restart;
    let mut restart_performed = false;
    let mut restart_error: Option<&'static str> = None;
    let mut aud_after = aud;
    if affected && restart_requested {
        let affected_guids = {
            let mut guids = endpoints_with_reference(&initial_endpoints);
            if let Some(j) = &journal_for_phase1 {
                for entry in &j.endpoints {
                    if render_only && entry.flow == "capture" {
                        continue;
                    }
                    if !guids.contains(&entry.guid) {
                        guids.push(entry.guid.clone());
                    }
                }
            }
            guids
        };
        let original_blocks = host.original_fxsound_installed || host.original_fxsound_running;
        // Empty guids is uncertain (pending removal/tampered journal): fail closed without asking.
        if !original_blocks
            && !affected_guids.is_empty()
            && time_to_restart(deadline)
            && !os.active_render_sessions(&affected_guids)
        {
            match os.restart_audiosrv() {
                Ok(status) => {
                    restart_performed = true;
                    aud_after = status;
                }
                Err(_) => restart_error = Some("audiosrv_restart"),
            }
        }
    }
    let phase2_allowed = !affected || restart_performed;
    if !phase2_allowed {
        // Pending removal: keep COM/AudioEngine, context keys, journal and DLL; lists stay clear.
        let pending_error = restart_error.unwrap_or("");
        if let Some(j) = journal_for_phase1.as_mut() {
            j.stage = match verb {
                RemovalVerb::Remove => Stage::Removing,
                RemovalVerb::Unhook => Stage::Unhooking,
            };
            if os.write_journal(j).is_err() {
                return Report::new(Exit::Failed, "failed: journal write while pending removal");
            }
        }
        let remove_files =
            verb == RemovalVerb::Unhook && options.restart_audio && !options.no_restart;
        let now_state = os.now_filetime();
        if let Err(error) = write_pending_state(
            os,
            &host,
            state_before.as_ref(),
            aud_after,
            now_state,
            verb,
            pending_error,
            false,
            remove_files,
        ) {
            return os_failure("EngineState write", &error);
        }
        let mut lines = Vec::new();
        let mut exit = if restart_error.is_some() {
            Exit::Failed
        } else {
            Exit::PendingRemoval
        };
        lines.push(if restart_error.is_some() {
            "failed: Audiosrv restart failed; endpoint lists are clear, removal stays pending".to_owned()
        } else if remove_files {
            "endpoint lists cleared; removal finishes after Windows restart (the helper and DLL stay until then)".to_owned()
        } else {
            "endpoint lists cleared; removal finishes after Windows restart (pending removal)".to_owned()
        });
        match os.schedule_finalize_task() {
            Ok(()) => {
                lines.push("scheduled the one-time finalizer for the next Windows start".to_owned())
            }
            Err(error) => {
                exit = Exit::Failed;
                lines.push(format!(
                    "the automatic finish could not be scheduled ({error}); after Windows restarts run crossfx-apo-setup.exe unhook --restart-audio"
                ));
            }
        }
        return Report::with_lines(exit, lines);
    }

    // ---- Phase 2: delete context keys, COM/AudioEngine, journal; update/delete EngineState ----
    let context_was_present = after_phase1.iter().any(|ep| ep.context_key_present)
        || journal_for_phase1
            .as_ref()
            .is_some_and(|j| j.endpoints.iter().any(|e| e.context_created));
    let mut context_deleted = false;
    let mut context_guids: Vec<String> = after_phase1
        .iter()
        .filter(|ep| ep.context_key_present)
        .map(|ep| ep.guid.clone())
        .collect();
    if let Some(j) = &journal_for_phase1 {
        for entry in &j.endpoints {
            if render_only && entry.flow == "capture" {
                continue;
            }
            if !context_guids.contains(&entry.guid) {
                context_guids.push(entry.guid.clone());
            }
        }
    }
    for guid in &context_guids {
        match os.delete_context_keys(guid) {
            Ok(()) => {
                if context_was_present {
                    context_deleted = true;
                }
            }
            Err(_) => {
                let now_state = os.now_filetime();
                let _ = write_removal_failure_state(
                    os,
                    &host,
                    state_before.as_ref(),
                    aud_after,
                    now_state,
                    verb,
                    "context_delete",
                );
                return Report::new(
                    Exit::Failed,
                    "failed: a context key could not be deleted; COM and journal kept",
                );
            }
        }
    }
    let com_was_present = com_present(&initial_com);
    if os.remove_com().is_err() {
        let now_state = os.now_filetime();
        let _ = write_removal_failure_state(
            os,
            &host,
            state_before.as_ref(),
            aud_after,
            now_state,
            verb,
            "com_delete",
        );
        return Report::new(
            Exit::Failed,
            "failed: the COM/AudioEngine keys could not be deleted; journal kept",
        );
    }
    match os.read_com_state() {
        Ok(after) if !com_present(&after) => {}
        _ => {
            let now_state = os.now_filetime();
            let _ = write_removal_failure_state(
                os,
                &host,
                state_before.as_ref(),
                aud_after,
                now_state,
                verb,
                "com_verify",
            );
            return Report::new(
                Exit::Failed,
                "failed: COM/AudioEngine keys are still present after deletion",
            );
        }
    }
    let had_journal = journal_for_phase1.is_some() || tampered;
    let mut journal_kept = false;
    if render_only && let Some(kept) = journal_for_phase1.as_ref().and_then(journal_without_render)
    {
        if let Err(error) = os.write_journal(&kept) {
            let now_state = os.now_filetime();
            let _ = write_removal_failure_state(
                os,
                &host,
                state_before.as_ref(),
                aud_after,
                now_state,
                verb,
                "journal_write",
            );
            return os_failure("journal write", &error);
        }
        journal_kept = true;
    }
    let journal_removed = had_journal && !journal_kept && os.delete_journal().is_err();
    if journal_removed {
        let now_state = os.now_filetime();
        let _ = write_removal_failure_state(
            os,
            &host,
            state_before.as_ref(),
            aud_after,
            now_state,
            verb,
            "journal_delete",
        );
        return Report::new(Exit::Failed, "failed: the journal could not be deleted");
    }
    let final_now = os.now_filetime();
    let journal_changed = had_journal && !journal_kept;
    let removed_something = changed_lists
        || context_deleted
        || com_was_present
        || journal_changed
        || pending_before
        || state_before.as_ref().is_some_and(|s| s.registered);
    let mut lines = Vec::new();
    if restart_performed {
        let dll = decide::dll_path(&host.program_files);
        log_old_dll_cleanup(os, &dll, &mut lines);
    }
    let (mut exit, message) = match verb {
        RemovalVerb::Remove => {
            let exit = if removed_something {
                Exit::Changed
            } else {
                Exit::Nothing
            };
            let outcome = if removed_something {
                OUTCOME_REMOVED
            } else {
                OUTCOME_NOTHING
            };
            if let Err(error) = write_state_fields(
                os,
                &host,
                state_before.as_ref(),
                aud_after,
                final_now,
                false,
                None,
                false,
                false,
                false,
                Some(true),
                outcome,
                "",
            ) {
                return os_failure("EngineState write", &error);
            }
            (
                exit,
                if removed_something {
                    "removed the APO registration"
                } else {
                    "nothing was registered; marked removed by user"
                },
            )
        }
        RemovalVerb::Unhook => {
            let state_was_present = state_before.is_some();
            if os.delete_state().is_err() {
                return Report::new(
                    Exit::Failed,
                    "failed: EngineState could not be deleted; the journal is gone",
                );
            }
            let exit = if removed_something || state_was_present {
                Exit::Changed
            } else {
                Exit::Nothing
            };
            (
                exit,
                if removed_something {
                    "unhooked the APO registration and removed EngineState"
                } else {
                    "nothing was registered; unhook finished"
                },
            )
        }
    };
    lines.push(message.to_owned());
    let mut finalizer_task_left = false;
    if pending_before && let Err(error) = os.delete_finalize_task() {
        // Keep the helper and DLL so the remaining ONSTART task can still run, find no pending
        // state and remove itself at the next start; never delete its executable behind it.
        finalizer_task_left = true;
        exit = Exit::Failed;
        lines.push(format!(
            "could not remove the scheduled finalizer task ({error}); the APO files stay in place so the task removes itself at the next Windows start"
        ));
    }
    // A manual completion (e.g. `unhook --restart-audio` after the scheduler failed to create
    // the finalizer task) of an uninstaller-created pending removal must also remove the APO
    // helper and DLL: schedule the same fixed post-exit cleanup now that registry/state/task
    // cleanup succeeded. If the task could not be removed, leave the files for its next-start
    // self-removal instead of creating an orphan task pointing at a deleted helper.
    if !finalizer_task_left
        && state_before
            .as_ref()
            .is_some_and(|s| s.pending_remove_files)
    {
        if let Err(error) = os.schedule_file_cleanup_after_exit() {
            lines.push(format!(
                "the APO files could not be scheduled for removal ({error}); remove crossfx-apo-setup.exe and crossfx_apo.dll by hand or run the uninstaller again"
            ));
            exit = Exit::Failed;
        } else {
            lines.push(
                "the APO files will be removed after this process exits (fixed system wrapper)"
                    .to_owned(),
            );
        }
    }
    Report::with_lines(exit, lines)
}

fn endpoint_or_any_reference(ep: &EndpointSnapshot) -> bool {
    let lists = [
        &ep.composite_efx,
        &ep.single_efx,
        &ep.composite_mfx,
        &ep.single_mfx,
    ];
    lists.iter().any(|value| match value {
        FxValue::Present(list) => list
            .iter()
            .any(|entry| entry.trim().eq_ignore_ascii_case(decide::CLSID)),
        _ => false,
    })
}

fn write_removal_failure_state<O: Os>(
    os: &mut O,
    host: &HostFacts,
    state_before: Option<&EngineState>,
    aud: AudiosrvStatus,
    now: u64,
    verb: RemovalVerb,
    code: &str,
) -> Result<(), OsError> {
    let mut st = state_before
        .cloned()
        .unwrap_or_else(|| EngineState::fresh(VERSION, now, aud.pid, host.boot_marker));
    st.registered = false;
    st.version = VERSION.to_owned();
    st.at = now;
    st.audiosrv_pid = aud.pid;
    st.boot_id = host.boot_marker;
    st.last_outcome = OUTCOME_FAILED.to_owned();
    st.last_error = code.to_owned();
    let _ = verb;
    os.write_state(&st)
}

/// Rollback of one run (`unhook --record-id=<R>`): a complete immediate undo of that run's
/// additions without restarting Audiosrv (SEC-A5). Phase 1 restores only the endpoints that run
/// added (CAS; modes only when created and still equal); COM/AudioEngine values are restored from
/// `com_prior` with a read-back, context keys created by the run are deleted, its journal entries
/// are removed (the journal is deleted when no earlier registration remains), and `EngineState`
/// is deleted when that run created it or updated to `rolled_back`. A rollback never leaves
/// `PendingRemoval` and never restarts. With earlier entries, the earlier registration's COM,
/// journal entries and state stay; when those entries are the microphone's alone, the journal and
/// the capture state stay for it and `Registered` goes back to 0, for no render APO is left.
#[allow(clippy::too_many_lines)]
fn rollback_record<O: Os>(
    os: &mut O,
    deadline: &Deadline<SystemClock>,
    host: &HostFacts,
    _options: &Options,
    journal_load: JournalLoad,
    run_id: &str,
) -> Report {
    let journal = match journal_load {
        JournalLoad::Absent => {
            return Report::new(
                Exit::Nothing,
                "rollback: no journal; nothing of that run to undo",
            );
        }
        JournalLoad::Tampered => {
            return Report::new(
                Exit::JournalTampered,
                "refused: the journal is tampered or of an unknown format; nothing changed",
            );
        }
        JournalLoad::Error(error) => return os_failure("journal read", &error),
        JournalLoad::Valid(journal) => journal,
    };
    let state_before = match os.read_state() {
        Ok(state) => state,
        Err(error) => return os_failure("EngineState read", &error),
    };
    if let Err(error) = os.list_endpoints() {
        return os_failure("endpoint enumeration", &error);
    }
    let now = os.now_filetime();
    let aud = match os.audiosrv_status() {
        Ok(status) => status,
        Err(error) => return os_failure("Audiosrv status", &error),
    };
    let target_entries: Vec<EndpointEntry> = journal
        .endpoints
        .iter()
        .filter(|e| e.added_by == run_id)
        .cloned()
        .collect();
    let remaining_entries: Vec<EndpointEntry> = journal
        .endpoints
        .iter()
        .filter(|e| e.added_by != run_id)
        .cloned()
        .collect();
    let com_owned = journal.com_changed_by_run.as_deref() == Some(run_id)
        || (journal.com_written && journal.com_added_by.as_deref() == Some(run_id));
    let state_owned = journal.engine_state_created_by.as_deref() == Some(run_id)
        && journal.journal_created_by == run_id;
    // What the journal must be kept for, and whether a render registration is part of it.
    let has_earlier_entries = !remaining_entries.is_empty() || journal.capture_com_written;
    let has_earlier_render = remaining_entries.iter().any(|e| e.flow != "capture");
    if target_entries.is_empty() && !com_owned && !state_owned {
        return Report::new(
            Exit::Nothing,
            format!("rollback: run {run_id} left nothing in the journal"),
        );
    }

    // ---- Phase 1 for this run's entries only ----
    let mut changed = false;
    let mut failed = 0_usize;
    let mut last_error: Option<&'static str> = None;
    for entry in &target_entries {
        match cas_unhook_entry(os, entry) {
            Ok(was_changed) => changed |= was_changed,
            Err(error) => {
                failed += 1;
                last_error = Some(unhook_error_code(&error));
            }
        }
    }
    if let Err(report) = deadline_check(deadline, "rescan") {
        return report;
    }
    let after_phase1 = match os.list_endpoints() {
        Ok(list) => list,
        Err(_) => {
            let _ = write_state_fields(
                os,
                host,
                state_before.as_ref(),
                aud,
                now,
                false,
                None,
                true,
                false,
                false,
                None,
                OUTCOME_FAILED,
                "scan_failed",
            );
            return Report::new(Exit::Failed, "rollback failed: endpoint rescan failed");
        }
    };
    let target_left = target_entries.iter().any(|entry| {
        after_phase1
            .iter()
            .find(|ep| ep.guid == entry.guid)
            .is_some_and(endpoint_composite_has_clsid)
    });
    let scan = scan_references(&after_phase1);
    if failed > 0 || target_left || scan.unreadable > 0 {
        let code = if scan.unreadable > 0 {
            "list_unreadable"
        } else if target_left
            || !scan.refs.is_empty() && target_entries.iter().any(|e| scan.refs.contains(&e.guid))
        {
            "rollback_verify"
        } else {
            last_error.unwrap_or("unhook_write")
        };
        // Do not set RemovedByUser on a rollback: only Registered=0, failed and the error code.
        let _ = write_removal_failure_state(
            os,
            host,
            state_before.as_ref(),
            aud,
            now,
            RemovalVerb::Unhook,
            code,
        );
        return Report::new(
            Exit::Failed,
            format!("rollback failed ({code}); COM, context keys and journal kept"),
        );
    }

    // Restore the COM/AudioEngine values this run overwrote (CAS read-back; SEC-8/SEC-A5).
    let mut did_something = false;
    if com_owned {
        let Some(prior) = &journal.com_prior else {
            return Report::new(Exit::Failed, "rollback failed: COM prior snapshot missing");
        };
        if os.restore_com_state(prior).is_err() {
            return Report::new(Exit::Failed, "rollback failed: COM restore failed");
        }
        match os.read_com_state() {
            Ok(current) if com_equals_prior(prior, &current) => {}
            _ => {
                return Report::new(
                    Exit::Failed,
                    "rollback failed: COM read-back differs from the prior state",
                );
            }
        }
        did_something = true;
    }
    // Delete only the context keys this run created.
    for entry in &target_entries {
        if entry.context_created && os.delete_context_keys(&entry.guid).is_err() {
            return Report::new(
                Exit::Failed,
                "rollback failed: a context key could not be deleted",
            );
        }
        if entry.context_created {
            did_something = true;
        }
    }

    if has_earlier_entries {
        // Earlier registration remains: remove only this run's entries from the journal and
        // keep the earlier COM values and EngineState registration.
        let mut new_journal = journal.clone();
        new_journal.endpoints = remaining_entries;
        new_journal.stage = Stage::Done;
        new_journal.run_id = run_id.to_owned();
        if com_owned && !has_earlier_render {
            // The render COM values are back at what they were before the run: this journal, now
            // the microphone's alone, no longer owns any.
            new_journal.com_written = false;
            new_journal.com_prior = None;
            new_journal.com_changed_by_run = None;
            new_journal.com_added_by = None;
        }
        if os.write_journal(&new_journal).is_err() {
            return Report::new(Exit::Failed, "rollback failed: journal write failed");
        }
        if let Some(st0) = state_before.as_ref() {
            let mut st = st0.clone();
            st.at = now;
            st.registered = has_earlier_render;
            if !has_earlier_render {
                st.restart_pending = false;
            }
            st.pending_removal = false;
            st.pending_remove_files = false;
            st.last_outcome = OUTCOME_ROLLED_BACK.to_owned();
            st.last_error.clear();
            if os.write_state(&st).is_err() {
                return Report::new(Exit::Failed, "rollback failed: EngineState write failed");
            }
        }
        return Report::with_lines(
            if target_entries.is_empty() && !did_something {
                Exit::Nothing
            } else {
                Exit::Changed
            },
            vec![format!(
                "rollback: removed run {run_id}'s entries; earlier {} kept",
                if has_earlier_render {
                    "registration"
                } else {
                    "microphone registration"
                }
            )],
        );
    }

    // No earlier entries: complete the undo immediately (never PendingRemoval; no restart).
    if os.delete_journal().is_err() {
        return Report::new(Exit::Failed, "rollback failed: journal delete failed");
    }
    did_something = true;
    if state_owned {
        if os.delete_state().is_err() {
            return Report::new(Exit::Failed, "rollback failed: EngineState delete failed");
        }
        did_something = true;
    } else if let Some(st0) = state_before.as_ref() {
        let mut st = st0.clone();
        st.at = os.now_filetime();
        st.registered = false;
        st.restart_pending = false;
        st.pending_removal = false;
        st.pending_remove_files = false;
        st.last_outcome = OUTCOME_ROLLED_BACK.to_owned();
        st.last_error.clear();
        if os.write_state(&st).is_err() {
            return Report::new(Exit::Failed, "rollback failed: EngineState write failed");
        }
        did_something = true;
    }
    let lines = vec![format!(
        "rollback of run {run_id} finished; nothing left pending"
    )];
    Report::with_lines(
        if did_something || changed {
            Exit::Changed
        } else {
            Exit::Nothing
        },
        lines,
    )
}

/// The journal with only its capture entries (and capture COM ownership) left after a render-only
/// removal, or `None` when nothing capture-related needs the journal. Validated before returning.
fn journal_without_render(journal: &Journal) -> Option<Journal> {
    let mut kept = journal.clone();
    kept.endpoints.retain(|entry| entry.flow == "capture");
    kept.stage = Stage::Done;
    let keep = !kept.endpoints.is_empty() || kept.capture_com_written;
    (keep && validate_journal(&kept)).then_some(kept)
}

/// Record a failure of the finalizer, or of a removal's last part, in `EngineState` while keeping
/// a pending removal and the scheduled task (the next Windows start retries).
fn record_finalizer_failure<O: Os>(
    os: &mut O,
    state: &EngineState,
    code: &str,
    now: u64,
) -> Result<(), OsError> {
    let mut st = state.clone();
    st.at = now;
    st.last_outcome = OUTCOME_FAILED.to_owned();
    st.last_error = code.to_owned();
    os.write_state(&st)
}

/// Hidden one-time finalizer (`crossfx-apo-setup.exe finalize`) run by the scheduled startup task
/// (SEC-A2/SEC-A4). Takes no arguments and reads no paths: it acts only when `EngineState` says a
/// removal is pending and Windows has restarted since that state was written (`BootId` differs);
/// verifies the render lists are clean, deletes the context keys, COM/AudioEngine, journal and
/// `EngineState` (or clears the pending flags for an app `remove`), drops the scheduled task, and
/// for an uninstaller-created pending removal schedules the fixed file cleanup after this process
/// exits. Any failure keeps the pending state and task so the next boot retries.
#[allow(clippy::too_many_lines)]
pub fn finalize<O: Os>(os: &mut O, deadline: &Deadline<SystemClock>) -> Report {
    if let Err(report) = begin_mutation(os, deadline) {
        return report;
    }
    let capture_remains = crate::capture::capture_registration_present(os);
    // Outputs whose switches the removal itself could not give back.
    let output_failures = if matches!(os.read_state(), Ok(Some(ref state)) if state.pending_removal)
    {
        settings::restore_outputs(os).1
    } else {
        Vec::new()
    };
    if !capture_remains {
        let capture_final = crate::capture::finalize_cleanup(os);
        if capture_final.failed {
            return Report::with_lines(
                Exit::Failed,
                vec![format!(
                    "finalizer: capture cleanup failed: {}",
                    capture_final.lines.join("; ")
                )],
            );
        }
    }
    let host = match os.host_facts() {
        Ok(host) => host,
        Err(error) => return os_failure("host facts", &error),
    };
    let state = match os.read_state() {
        Ok(Some(state)) => state,
        Ok(None) => {
            return match os.delete_finalize_task() {
                Ok(()) => Report::new(
                    Exit::Nothing,
                    "finalizer: no pending removal and no state; nothing to do",
                ),
                Err(error) => Report::new(
                    Exit::Failed,
                    format!(
                        "finalizer: no pending removal, but the scheduled task could not be removed ({error})"
                    ),
                ),
            };
        }
        Err(error) => return os_failure("EngineState read", &error),
    };
    if !state.pending_removal {
        return match os.delete_finalize_task() {
            Ok(()) => Report::new(
                Exit::Nothing,
                "finalizer: no pending removal; scheduled task removed",
            ),
            Err(error) => Report::new(
                Exit::Failed,
                format!(
                    "finalizer: no pending removal, but the scheduled task could not be removed ({error})"
                ),
            ),
        };
    }
    // The scheduled task runs at startup; if it is started while Windows has not restarted since
    // the pending state (same BootId within the tick-derived marker's drift), the old audiodg may
    // still hold the APO. Wait for the next start; the ONSTART task stays in place.
    if boot_marker_matches(state.boot_id, host.boot_marker) {
        return Report::new(
            Exit::PendingRemoval,
            "finalizer: Windows has not restarted since the removal was left pending; it will finish at the next start",
        );
    }
    let now = os.now_filetime();
    if !output_failures.is_empty() {
        let _ = record_finalizer_failure(os, &state, OUTPUT_SETTINGS, now);
        let mut report = Report::with_lines(Exit::Failed, output_failures);
        report.lines.push(
            "finalizer: a Windows setting of an output could not be put back; pending removal kept"
                .to_owned(),
        );
        return report;
    }
    let endpoints = match os.list_endpoints() {
        Ok(list) => list,
        Err(error) => {
            let _ = record_finalizer_failure(os, &state, "scan_failed", now);
            return Report::new(
                Exit::Failed,
                format!("finalizer: endpoint rescan failed ({error}); pending removal kept"),
            );
        }
    };
    // Bounded rescan cleanup of all four FX lists (composite/single EFX and MFX) on every render
    // endpoint: remove only our compiled CLSID, preserve foreign entries, fail closed on malformed
    // or unreadable lists (before any registry deletion).
    for ep in &endpoints {
        if let Err(error) = rescan_clean_endpoint(os, &ep.guid) {
            let code = unhook_error_code(&error);
            let _ = record_finalizer_failure(os, &state, code, now);
            return Report::new(
                Exit::Failed,
                format!(
                    "finalizer: endpoint lists could not be cleaned ({code}); COM, context keys and journal kept"
                ),
            );
        }
    }
    let endpoints = match os.list_endpoints() {
        Ok(list) => list,
        Err(error) => {
            let _ = record_finalizer_failure(os, &state, "scan_failed", now);
            return Report::new(
                Exit::Failed,
                format!("finalizer: endpoint rescan failed ({error}); pending removal kept"),
            );
        }
    };
    let scan = scan_references(&endpoints);
    if !scan.is_clean() {
        let code = if scan.unreadable > 0 {
            "list_unreadable"
        } else {
            "residue"
        };
        let _ = record_finalizer_failure(os, &state, code, now);
        return Report::new(
            Exit::Failed,
            format!(
                "finalizer: endpoint lists still hold the APO or could not be verified ({code}); COM, context keys and journal kept"
            ),
        );
    }
    let journal_load = load_journal(os);
    if let JournalLoad::Error(error) = &journal_load {
        let _ = record_finalizer_failure(os, &state, "journal_read", now);
        return Report::new(
            Exit::Failed,
            format!("finalizer: journal read failed ({error}); pending removal kept"),
        );
    }
    let mut context_guids: Vec<String> = endpoints
        .iter()
        .filter(|ep| ep.context_key_present)
        .map(|ep| ep.guid.clone())
        .collect();
    if let JournalLoad::Valid(journal) = &journal_load {
        for entry in &journal.endpoints {
            if capture_remains && entry.flow == "capture" {
                continue;
            }
            if !context_guids.contains(&entry.guid) {
                context_guids.push(entry.guid.clone());
            }
        }
    }
    for guid in &context_guids {
        if os.delete_context_keys(guid).is_err() {
            let _ = record_finalizer_failure(os, &state, "context_delete", now);
            return Report::new(
                Exit::Failed,
                "finalizer: a context key could not be deleted; pending removal kept",
            );
        }
    }
    if os.remove_com().is_err() {
        let _ = record_finalizer_failure(os, &state, "com_delete", now);
        return Report::new(
            Exit::Failed,
            "finalizer: the COM/AudioEngine keys could not be deleted; pending removal kept",
        );
    }
    match os.read_com_state() {
        Ok(after) if !com_present(&after) => {}
        _ => {
            let _ = record_finalizer_failure(os, &state, "com_verify", now);
            return Report::new(
                Exit::Failed,
                "finalizer: COM/AudioEngine keys are still present after deletion; pending removal kept",
            );
        }
    }
    let had_journal = os.journal_present();
    let mut journal_kept = false;
    if capture_remains
        && let JournalLoad::Valid(journal) = &journal_load
        && let Some(kept) = journal_without_render(journal)
    {
        if let Err(error) = os.write_journal(&kept) {
            let _ = record_finalizer_failure(os, &state, "journal_write", now);
            return os_failure("finalizer: journal write", &error);
        }
        journal_kept = true;
    }
    if (had_journal || matches!(journal_load, JournalLoad::Tampered))
        && !journal_kept
        && os.delete_journal().is_err()
    {
        let _ = record_finalizer_failure(os, &state, "journal_delete", now);
        return Report::new(
            Exit::Failed,
            "finalizer: the journal could not be deleted; pending removal kept",
        );
    }
    // The flag is of an uninstall. With crossfx.exe there CrossFX is installed (again), and its
    // files stay, also when its installer's set-up could not get as far as clearing the flag.
    let remove_files = state.pending_remove_files && !os.app_installed();
    // Registry cleanup finished. Now update/delete EngineState and remove the scheduled task; only
    // after both succeed is the post-exit file cleanup scheduled (so a failure never leaves a
    // pending state with the helper deleted or an orphan SYSTEM task).
    let state_was_deleted = if remove_files {
        if let Err(error) = os.delete_state() {
            let _ = record_finalizer_failure(os, &state, "state_delete", now);
            return Report::new(
                Exit::Failed,
                format!(
                    "finalizer: EngineState could not be deleted ({error}); COM and journal are gone, pending removal kept and the APO files stay"
                ),
            );
        }
        true
    } else if state.removed_by_user {
        let aud = os.audiosrv_status().unwrap_or_default();
        if let Err(error) = write_state_fields(
            os,
            &host,
            Some(&state),
            aud,
            now,
            false,
            None,
            false,
            false,
            false,
            Some(true),
            OUTCOME_REMOVED,
            "",
        ) {
            return os_failure("EngineState write", &error);
        }
        false
    } else {
        if let Err(error) = os.delete_state() {
            let _ = record_finalizer_failure(os, &state, "state_delete", now);
            return Report::new(
                Exit::Failed,
                format!(
                    "finalizer: EngineState could not be deleted ({error}); COM and journal are gone, pending removal kept and the APO files stay"
                ),
            );
        }
        true
    };
    let mut lines = vec![if journal_kept {
        "finalizer: pending render-only removal finished after the Windows restart; the microphone registration stays"
            .to_owned()
    } else {
        "finalizer: pending removal finished after the Windows restart; COM, context keys and journal are gone".to_owned()
    }];
    if let Err(error) = os.delete_finalize_task() {
        if state_was_deleted {
            // State is gone but the task remains: try to restore the pending state (with its file
            // removal intent) so the next start retries the whole idempotent finalizer; if that
            // fails too, the task's no-state path removes itself at the next start. The APO files
            // are not scheduled for deletion until the task cleanup succeeds.
            let mut restored = state.clone();
            restored.at = now;
            restored.last_outcome = OUTCOME_FAILED.to_owned();
            restored.last_error = "task_delete".to_owned();
            match os.write_state(&restored) {
                Ok(()) => lines.push(format!(
                    "finalizer: the scheduled finalizer task could not be removed ({error}); pending state restored for the next start and the APO files stay"
                )),
                Err(write_error) => lines.push(format!(
                    "finalizer: the scheduled finalizer task could not be removed ({error}) and the pending state could not be restored ({write_error}); the task removes itself at the next start and the APO files stay"
                )),
            }
        } else {
            lines.push(format!(
                "finalizer: the scheduled finalizer task could not be removed ({error}); it removes itself at the next start"
            ));
        }
        return Report::with_lines(Exit::Failed, lines);
    }
    if remove_files {
        if let Err(error) = os.schedule_file_cleanup_after_exit() {
            // State and task were already cleaned; restore the pending state and the task so the
            // next start retries instead of leaving the uninstall half-finished with files on disk.
            let mut restored = state.clone();
            restored.at = now;
            restored.last_outcome = OUTCOME_FAILED.to_owned();
            restored.last_error = "file_cleanup".to_owned();
            let restored_state = os.write_state(&restored).is_ok();
            let restored_task = os.schedule_finalize_task().is_ok();
            if restored_state && restored_task {
                return Report::new(
                    Exit::Failed,
                    format!(
                        "finalizer: the APO file cleanup could not be scheduled ({error}); pending state and task restored for the next start; the APO files stay"
                    ),
                );
            }
            return Report::new(
                Exit::Failed,
                format!(
                    "finalizer: the APO file cleanup could not be scheduled ({error}); state restored={restored_state}, task restored={restored_task}; the APO files stay until removed by hand or a later uninstall"
                ),
            );
        }
        lines.push(
            "the APO files will be removed after this process exits (fixed system wrapper)"
                .to_owned(),
        );
    } else {
        lines.push(
            "the APO files were left in place (only an uninstaller-created pending removal removes them, and only with CrossFX gone)"
                .to_owned(),
        );
    }
    Report::with_lines(Exit::Changed, lines)
}

/// The `IAudioProcessingObject` IID the helper writes (exposed for tests and the fake).
#[must_use]
pub fn interface_iid() -> String {
    let iid = apo_interface_iid();
    debug_assert!(decide::is_braced_guid(&iid), "IID format: {iid}");
    iid
}
