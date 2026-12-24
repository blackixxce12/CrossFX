//! The pure decisions of the APO helper: eligibility of a render endpoint (EFX only, rev 4
//! R4-D36/R4-D41 and the review corrections), the copy bound, the `register --from-installer`
//! due/not-due table, and the removal reference scan. No system call and no mutation lives here:
//! every rule is a function of the snapshot the [`crate::os::Os`] read.

use crossfx_core::apo::{
    APO_CONTEXT_GUID, APO_DLL_NAME, APO_JOURNAL_KEY, APO_SETUP_EXE, APO_STATE_KEY,
    CLSID_RENDER_APO, HARDWARE_ENUMERATORS, PKEY_COMPOSITE_FX_ENDPOINT, PKEY_DISABLE_SYSFX,
    PKEY_EFX_MODES, PKEY_FX_ENDPOINT, WIN11_MIN_BUILD,
};
pub use crossfx_core::apo::{APO_DEFAULT_ON, MODE_DEFAULT};
use crossfx_core::fxvad::{self, DeviceFacts};

use crate::cli::ItemChoice;
use crate::os::{EndpointSnapshot, FxValue, HostFacts, NativeArch};

/// The helper's compiled-in names and keys, re-exported from `crossfx_core::apo` so the engine
/// and the fake never spell a second copy.
pub const CLSID: &str = CLSID_RENDER_APO;
/// The CAPX context GUID.
pub const CONTEXT_GUID: &str = APO_CONTEXT_GUID;
/// `PKEY_CompositeFX_EndpointEffectClsid`, the EFX composite list (`{d04e05a6-…},15`).
pub const PKEY_COMPOSITE_EFX: &str = PKEY_COMPOSITE_FX_ENDPOINT;
/// `PKEY_FX_EndpointEffectClsid`, the EFX single list (`{d04e05a6-…},7`), never written.
pub const PKEY_SINGLE_EFX: &str = PKEY_FX_ENDPOINT;
/// `PKEY_EFX_ProcessingModes_Supported_For_Streaming` (`{d3993a3f-…},7`): the EFX modes list.
pub const PKEY_EFX_MODES_KEY: &str = PKEY_EFX_MODES;
/// `PKEY_AudioEndpoint_Disable_SysFx`, read only (never written).
pub const PKEY_DISABLE_SYSFX_KEY: &str = PKEY_DISABLE_SYSFX;
/// The Windows effect-pack name value (`{d04e05a6-…},27`), read only.
pub const PKEY_EFFECT_PACK_NAME: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},27";
/// The Windows effect-pack enabled value (`{d04e05a6-…},28`), read only.
pub const PKEY_EFFECT_PACK_ENABLED: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},28";
/// `PKEY_CompositeFX_ModeEffectClsid` (`{d04e05a6-…},14`): read only by the removal rescan.
pub const PKEY_COMPOSITE_MFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},14";
/// `PKEY_FX_ModeEffectClsid` (`{d04e05a6-…},6`): read only by the removal rescan.
pub const PKEY_SINGLE_MFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},6";
/// `PKEY_Device_Combined…` Bluetooth flag in the endpoint `Properties` (`{b3f8fa53-…},41`).
/// Present = a combined Bluetooth endpoint, excluded from eligibility in 1.2.0 (review
/// correction 1).
pub const PKEY_COMBINED_BLUETOOTH: &str = "{b3f8fa53-0004-438e-9003-51a46e139bfc},41";
/// The install folder name under Program Files.
pub const INSTALL_FOLDER: &str = crossfx_hardening::place::INSTALL_FOLDER;
/// The APO DLL name (compiled in).
pub const DLL_NAME: &str = APO_DLL_NAME;
/// The helper's own image name (the placement check).
pub const HELPER_NAME: &str = APO_SETUP_EXE;
/// The admin-only journal key.
pub const JOURNAL_KEY: &str = APO_JOURNAL_KEY;
/// The readable state key.
pub const STATE_KEY: &str = APO_STATE_KEY;
/// `HKLM\SOFTWARE\CrossFX\Mode`'s value name read from `HKEY_USERS\<SID>`.
pub const SAVED_AUDIO_MODE_VALUE: &str = "audio_mode";
// `APO_DEFAULT_ON` is `crossfx_core::apo::APO_DEFAULT_ON` (re-exported above): the single build
// constant the engine and the release-gate record check. The helper's due table takes it as a
// parameter (`FromInstallerInput::default_on`) so tests cover both values.

/// The driver step's outcome the installer passes to `register --from-installer` (rev 4 R4-D41).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverOutcome {
    /// `not_run` (missing or the driver task was skipped).
    NotRun,
    /// A numeric exit code of `crossfx-driver-setup.exe`.
    Code(u32),
}

impl DriverOutcome {
    /// Working driver of CrossFX installed: `0` (installed), `30` (restart pending) and `2`
    /// (`Nothing`, the current driver already installed; review correction 3).
    #[must_use]
    pub const fn is_working(self) -> bool {
        matches!(self, Self::Code(0 | 30 | 2))
    }

    /// An FxSound driver is present (another program's): `5` (other working) and `3` (original
    /// FxSound installed) mean the installer must not add the APO.
    #[must_use]
    pub const fn is_fxsound_present(self) -> bool {
        matches!(self, Self::Code(5 | 3))
    }

    /// The numeric code for the JSON/text logs; `None` for `not_run`.
    #[must_use]
    pub const fn code(self) -> Option<u32> {
        match self {
            Self::NotRun => None,
            Self::Code(code) => Some(code),
        }
    }
}

/// Resolve the driver step outcome of this run at deferred-action time (MSI `--run-start`): the
/// stored `FxvadOutcome` code when `FxvadOutcomeTime >= run_start` (written by this run's driver
/// step), else `not_run` (no driver build, feature left out, or an older value). Pure so the due
/// table and the resolution rows are testable without the registry.
#[must_use]
pub const fn resolve_driver_outcome(
    outcome: Option<u32>,
    time: Option<u64>,
    run_start: u64,
) -> DriverOutcome {
    match (outcome, time) {
        (Some(code), Some(written)) if written >= run_start => DriverOutcome::Code(code),
        _ => DriverOutcome::NotRun,
    }
}

/// What `register --from-installer` decides from the host, the driver outcome and the saved mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FromInstallerAction {
    /// Windows 10, ARM64, or SAC enforcing with no previous registration: no-op, exit 2, no
    /// writes.
    NoopUnsupported,
    /// Supported host, but not due (working/present driver, `RemovedByUser`, saved mode and
    /// default-off): ensure `EngineState` with `Registered = 0`, `LastOutcome = nothing`.
    NoopEnsureState,
    /// SAC enforcing with a previous registration: two-phase unhook (phase 1 lists, no restart),
    /// `EngineState` `Registered=0`, `LastOutcome=nothing`, `LastError=smart_app_control`, exit 2.
    CleanupSac,
    /// Supported host, and the user unticked the APO in the installer: as `NoopEnsureState`, and
    /// `RemovedByUser = 1`, so that a later installer does not add what was declined.
    NoopDeclined,
    /// Register COM + all eligible endpoints (or repoint an existing registration regardless of
    /// the due check), with `EngineState` mirrored last.
    Register,
}

/// The saved `audio_mode` of the active console user (`HKEY_USERS\<SID>\Software\CrossFX\Mode`,
/// value `audio_mode`) classified for the from-installer table: absent, unreadable (the Os returns
/// `None`) or the text `auto` are [`Self::Auto`]; `apo` is [`Self::Apo`]; any other saved value
/// (`cable`, `fxsound-crossfx`, `fxsound-other`, unknown) is [`Self::Other`] and never triggers the
/// default-on path (review addendum).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedAudioMode {
    /// Absent, unreadable, error or `auto`.
    Auto,
    /// `apo`.
    Apo,
    /// An explicit other mode (`cable`, a driver mode, unknown).
    Other,
}

impl SavedAudioMode {
    /// Classify what `Os::saved_audio_mode` returned (error tolerance: `None` = absent/unreadable
    /// = `auto`).
    #[must_use]
    pub fn from_saved(raw: Option<String>) -> Self {
        match raw {
            None => Self::Auto,
            Some(value) if value.trim().eq_ignore_ascii_case("auto") => Self::Auto,
            Some(value) if value.trim().eq_ignore_ascii_case("apo") => Self::Apo,
            Some(_) => Self::Other,
        }
    }
}

/// The inputs of [`decide_from_installer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FromInstallerInput {
    /// Windows 11 (`build >= 22000`).
    pub win11: bool,
    /// Native x64.
    pub x64: bool,
    /// Smart App Control enforcing (`VerifiedAndReputablePolicyState == 1`).
    pub sac: bool,
    /// The driver step's outcome passed on the command line.
    pub driver_outcome: DriverOutcome,
    /// A render endpoint's parent devnode is FxSound-classified and working.
    pub pnp_fxsound_working: bool,
    /// A previous registration exists (journal done entries / `EngineState.Registered = 1` /
    /// an endpoint listing our CLSID).
    pub existing_registration: bool,
    /// `EngineState.RemovedByUser = 1`.
    pub removed_by_user: bool,
    /// The active console user's saved `audio_mode`, classified.
    pub saved_mode: SavedAudioMode,
    /// The build's default-on constant (`APO_DEFAULT_ON`; a parameter for tests).
    pub default_on: bool,
}

/// The `register --from-installer` table (review correction 3 and its addendum; corrected rev 4
/// R4-D41):
///
/// 1. Windows 10 or not x64 → [`FromInstallerAction::NoopUnsupported`] (exit 2, no writes);
/// 2. SAC enforcing → [`FromInstallerAction::CleanupSac`] if a registration exists, else
///    [`FromInstallerAction::NoopUnsupported`] (exit 2, no writes);
/// 3. a previous registration exists → [`FromInstallerAction::Register`] (an upgrade always
///    repoints/re-registers regardless of the due check);
/// 4. `RemovedByUser = 1` → [`FromInstallerAction::NoopEnsureState`];
/// 5. a working driver (0/30/2), an FxSound-present outcome (5/3) or a working FxSound-classified
///    PnP devnode → [`FromInstallerAction::NoopEnsureState`];
/// 6. saved `audio_mode == apo`, or (`APO_DEFAULT_ON` and saved mode is `auto`/absent/unreadable)
///    → [`FromInstallerAction::Register`];
/// 7. otherwise (including an explicit `cable`/driver mode with default-on) →
///    [`FromInstallerAction::NoopEnsureState`].
#[must_use]
pub const fn decide_from_installer(input: FromInstallerInput) -> FromInstallerAction {
    if !input.win11 || !input.x64 {
        return FromInstallerAction::NoopUnsupported;
    }
    if input.sac {
        return if input.existing_registration {
            FromInstallerAction::CleanupSac
        } else {
            FromInstallerAction::NoopUnsupported
        };
    }
    if input.existing_registration {
        return FromInstallerAction::Register;
    }
    if input.removed_by_user {
        return FromInstallerAction::NoopEnsureState;
    }
    if input.driver_outcome.is_working()
        || input.driver_outcome.is_fxsound_present()
        || input.pnp_fxsound_working
    {
        return FromInstallerAction::NoopEnsureState;
    }
    let due = match input.saved_mode {
        SavedAudioMode::Apo => true,
        SavedAudioMode::Auto => input.default_on,
        SavedAudioMode::Other => false,
    };
    if due {
        FromInstallerAction::Register
    } else {
        FromInstallerAction::NoopEnsureState
    }
}

/// [`decide_from_installer`] under the user's word on the installer's APO item. It never lifts a
/// refusal of the computer, and never takes an existing registration away: an unticked box leaves
/// what is installed, as the driver's does, and the upgrade still renews it.
#[must_use]
pub const fn decide_with_choice(
    input: FromInstallerInput,
    choice: ItemChoice,
) -> FromInstallerAction {
    use FromInstallerAction::{NoopDeclined, NoopEnsureState, Register};
    let own = decide_from_installer(input);
    if !matches!(own, Register | NoopEnsureState) || input.existing_registration {
        return own;
    }
    match choice {
        ItemChoice::Auto => own,
        ItemChoice::On => Register,
        ItemChoice::Off => NoopDeclined,
        ItemChoice::Keep => NoopEnsureState,
    }
}

/// Why this computer cannot run the APO, as a short code, or `None`: the refusals of `register`,
/// `plan`'s and the installers' page's.
#[must_use]
pub fn host_refusal(host: &HostFacts) -> Option<&'static str> {
    if !is_windows_11(host.windows_build) {
        return Some("windows_10");
    }
    match host.native_arch {
        NativeArch::Arm64 => Some("arm64"),
        NativeArch::Other => Some("not_x64"),
        NativeArch::X64 if host.sac_enforcing => Some("smart_app_control"),
        NativeArch::X64 if host.console_user_sid.is_none() => Some("console_sid_missing"),
        NativeArch::X64 => None,
    }
}

/// Whether `text` is a braced GUID, `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}` (case-insensitive).
/// Untrusted registry values are checked before they can steer a registry path or a write.
#[must_use]
pub fn is_braced_guid(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 38 || bytes[0] != b'{' || bytes[37] != b'}' {
        return false;
    }
    for (index, byte) in bytes.iter().enumerate().take(37).skip(1) {
        let is_hyphen = matches!(index, 9 | 14 | 19 | 24);
        if is_hyphen {
            if *byte != b'-' {
                return false;
            }
        } else if !byte.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

/// A malformed or unreadable FX property value (fail closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MalformedFx;

/// Whether a list of registry FX entries is well-formed: every entry is a braced GUID after
/// trimming; an all-empty or single empty list is the absent/empty list (`Ok(None)`). Any
/// malformed entry fails closed (`Err`).
///
/// # Errors
/// A value is malformed (wrong type, empty entry inside a list, an entry that is not a GUID).
pub fn normalized_list(value: &FxValue<Vec<String>>) -> Result<Option<Vec<String>>, MalformedFx> {
    match value {
        FxValue::Absent => Ok(None),
        FxValue::Malformed => Err(MalformedFx),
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
                    return Err(MalformedFx);
                }
                out.push(trimmed.to_owned());
            }
            Ok(Some(out))
        }
    }
}

/// List equality ignoring ASCII case of the GUID entries? We keep case-sensitive for CAS (the
/// registry holds our uppercase writes and vendor values as read), with a helper for our CLSID
/// membership that ignores case.
#[must_use]
pub fn list_contains_clsid(list: &[String]) -> bool {
    list.iter().any(|entry| entry.eq_ignore_ascii_case(CLSID))
}

/// The planned EFX registration of one eligible endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EligiblePlan {
    /// The EFX composite list before our write (`None` = absent/empty).
    pub composite_prior: Option<Vec<String>>,
    /// The composite list we write: `[CrossFX, ...existing without CrossFX]`.
    pub composite_planned: Vec<String>,
    /// The current composite already contains our CLSID.
    pub already_listed: bool,
    /// The composite list differs from `composite_planned` (or is absent): a write is needed.
    pub needs_composite_write: bool,
    /// The EFX modes list before our write (`None` = absent/empty).
    pub modes_prior: Option<Vec<String>>,
    /// The modes list to write when we create it (`Some([MODE_DEFAULT])`), else `None`.
    pub modes_planned: Option<Vec<String>>,
    /// Whether the modes list must be written.
    pub needs_modes_write: bool,
}

/// The verdict on one render endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Eligible: the planned EFX write (possibly already complete).
    Eligible(EligiblePlan),
    /// Skipped, with the short state code plan/status JSON prints (`enhancements_off`,
    /// `effect_pack`, `combined_bluetooth`, `not_hardware`, `fxsound_endpoint`,
    /// `missing_fx_properties`, `malformed_fx`, `no_default_mode`, `vendor_without_modes`,
    /// `copy_bound`).
    Ineligible {
        /// The short reason code.
        reason: &'static str,
    },
}

/// How the `on_hardware_bus` flag of the FxSound classifier is built: the enumerator is in the
/// exact compiled-in hardware list (case-insensitive; no `BLUETOOTHLEDEVICE`, correction 1).
#[must_use]
pub fn on_hardware_bus(enumerator: &str) -> bool {
    let trimmed = enumerator.trim();
    !trimmed.is_empty()
        && HARDWARE_ENUMERATORS
            .iter()
            .any(|known| known.eq_ignore_ascii_case(trimmed))
}

/// Build the FxSound classifier facts of an endpoint's parent devnode.
#[must_use]
pub fn device_facts(ep: &EndpointSnapshot) -> DeviceFacts<'_> {
    DeviceFacts {
        service: ep.service.as_deref(),
        hardware_ids: &ep.hardware_ids,
        compatible_ids: &ep.compatible_ids,
        friendly_name: &ep.friendly_name,
        adapter_name: &ep.adapter_name,
        on_hardware_bus: on_hardware_bus(&ep.enumerator),
    }
}

/// Whether any render endpoint's parent devnode is classified as FxSound's driver by
/// `fxvad::classify` and is working (no devnode problem): the from-installer gate's PnP half
/// (review correction 3).
#[must_use]
pub fn fxvad_driver_present(endpoints: &[EndpointSnapshot]) -> bool {
    endpoints
        .iter()
        .any(|ep| ep.devnode_working && fxvad::classify(&device_facts(ep)).is_some())
}

/// Whether an output is a real playback device of its own, with effects at all: what the two
/// switches of `repair --output-…` may be changed on. Whether CrossFX's effect fits it is
/// [`evaluate_endpoint`]'s question, asked once the switches are set.
#[must_use]
pub fn is_hardware_output(ep: &EndpointSnapshot) -> bool {
    on_hardware_bus(&ep.enumerator)
        && fxvad::classify(&device_facts(ep)).is_none()
        && !ep.combined_bluetooth
        && ep.has_fx_properties
}

/// Evaluate one render endpoint against the EFX-only eligibility rules (rev 4 R4-D36/R4-D41 and
/// review correction 2). `machine_registered` answers the copy bound: the CLSID is registered
/// machine-wide under `HKLM\SOFTWARE\Classes\CLSID\{cls}\InprocServer32`.
pub fn evaluate_endpoint(
    ep: &EndpointSnapshot,
    machine_registered: &mut dyn FnMut(&str) -> bool,
) -> Verdict {
    if !on_hardware_bus(&ep.enumerator) {
        return Verdict::Ineligible {
            reason: "not_hardware",
        };
    }
    if fxvad::classify(&device_facts(ep)).is_some() {
        return Verdict::Ineligible {
            reason: "fxsound_endpoint",
        };
    }
    if ep.combined_bluetooth {
        return Verdict::Ineligible {
            reason: "combined_bluetooth",
        };
    }
    if !ep.has_fx_properties {
        return Verdict::Ineligible {
            reason: "missing_fx_properties",
        };
    }
    match ep.disable_sysfx {
        FxValue::Malformed => {
            return Verdict::Ineligible {
                reason: "malformed_fx",
            };
        }
        FxValue::Present(1) => {
            return Verdict::Ineligible {
                reason: "enhancements_off",
            };
        }
        FxValue::Absent | FxValue::Present(_) => {}
    }
    match ep.effect_pack_active {
        FxValue::Malformed => {
            return Verdict::Ineligible {
                reason: "malformed_fx",
            };
        }
        FxValue::Present(true) => {
            return Verdict::Ineligible {
                reason: "effect_pack",
            };
        }
        FxValue::Absent | FxValue::Present(false) => {}
    }

    // The composite list (`,15`): absent/empty -> None; malformed or wrong type -> ineligible.
    let composite_prior = match normalized_list(&ep.composite_efx) {
        Ok(list) => list,
        Err(MalformedFx) => {
            return Verdict::Ineligible {
                reason: "malformed_fx",
            };
        }
    };

    // Vendor entries we prepend after our CLSID.
    let vendor: Vec<String> = if let Some(existing) = &composite_prior {
        existing
            .iter()
            .filter(|entry| !entry.eq_ignore_ascii_case(CLSID))
            .cloned()
            .collect()
    } else {
        // Single-only (`{d04e05a6-…},7`) or clean slot: read the single list for vendor entries.
        let single = match normalized_list(&ep.single_efx) {
            Ok(list) => list,
            Err(MalformedFx) => {
                return Verdict::Ineligible {
                    reason: "malformed_fx",
                };
            }
        };
        let Some(single) = single else {
            return finish_clean_or_modes(ep, None, Vec::new());
        };
        let mut vendor = Vec::new();
        for entry in single {
            if entry.eq_ignore_ascii_case(CLSID) {
                // Never copy CrossFX's own CLSID twice.
                continue;
            }
            if !machine_registered(&entry) {
                return Verdict::Ineligible {
                    reason: "copy_bound",
                };
            }
            vendor.push(entry);
        }
        return finish_planned(ep, None, vendor, true);
    };

    // Composite present: prepend our CLSID, dedup any existing copies of it.
    let has_vendor = !vendor.is_empty();
    let _ = has_vendor;
    finish_planned_composite(ep, composite_prior, vendor)
}

/// Case of a clean slot (no composite, no single entries): create composite `[CLSID]` and (when
/// efx_modes is absent/empty) the modes list `[DEFAULT]`.
fn finish_clean_or_modes(
    ep: &EndpointSnapshot,
    composite_prior: Option<Vec<String>>,
    vendor: Vec<String>,
) -> Verdict {
    finish_planned(ep, composite_prior, vendor, true)
}

/// Build the plan from the composite prior and vendor entries, applying the efx_modes rules:
/// * existing non-empty efx_modes must contain `MODE_DEFAULT`, else `no_default_mode`;
/// * composite present with vendor entries and no efx_modes → `vendor_without_modes`;
/// * otherwise, absent/empty efx_modes is created as `[MODE_DEFAULT]` (clean, single-only, or a
///   composite holding only our own CLSID).
fn finish_planned_composite(
    ep: &EndpointSnapshot,
    composite_prior: Option<Vec<String>>,
    vendor: Vec<String>,
) -> Verdict {
    let composite_had_vendor = composite_prior.is_some() && !vendor.is_empty();
    let _ = composite_had_vendor;
    finish_planned(ep, composite_prior, vendor, false)
}

fn finish_planned(
    ep: &EndpointSnapshot,
    composite_prior: Option<Vec<String>>,
    vendor: Vec<String>,
    _single_or_clean: bool,
) -> Verdict {
    let modes_prior = match normalized_list(&ep.efx_modes) {
        Ok(list) => list,
        Err(MalformedFx) => {
            return Verdict::Ineligible {
                reason: "malformed_fx",
            };
        }
    };
    if modes_prior.as_ref().is_some_and(|modes| {
        !modes
            .iter()
            .any(|mode| mode.eq_ignore_ascii_case(MODE_DEFAULT))
    }) {
        return Verdict::Ineligible {
            reason: "no_default_mode",
        };
    }
    let composite_present_vendor =
        composite_prior.is_some() && vendor.iter().any(|e| !e.eq_ignore_ascii_case(CLSID));
    // "vendor EFX entries present (single or composite) with no efx_modes -> ineligible (do not
    // create modes in that case)" applies to a composite list holding vendor entries; a
    // single-only list is copied under the copy bound with the modes list created if absent
    // (correction 2's single-only case). A clean slot also creates both.
    if modes_prior.is_none() && composite_present_vendor {
        return Verdict::Ineligible {
            reason: "vendor_without_modes",
        };
    }
    let modes_planned = if modes_prior.is_none() {
        Some(vec![MODE_DEFAULT.to_owned()])
    } else {
        None
    };
    let already_listed = composite_prior
        .as_ref()
        .is_some_and(|list| list_contains_clsid(list));
    let mut composite_planned = Vec::with_capacity(vendor.len() + 1);
    composite_planned.push(CLSID.to_owned());
    for entry in &vendor {
        if !entry.eq_ignore_ascii_case(CLSID) {
            composite_planned.push(entry.clone());
        }
    }
    let needs_composite_write = composite_prior.as_ref() != Some(&composite_planned);
    let needs_modes_write = modes_planned.is_some();
    Verdict::Eligible(EligiblePlan {
        composite_prior,
        composite_planned,
        already_listed,
        needs_composite_write,
        modes_prior,
        modes_planned,
        needs_modes_write,
    })
}

/// The result of scanning every render endpoint's four FX lists for CrossFX's CLSID (removal
/// phase-1 proof, review correction 2): the endpoints whose `,15`, `,7`, `,14` or `,6` list still
/// holds our CLSID, and how many relevant values were malformed/unreadable.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReferenceScan {
    /// GUIDs of endpoints whose relevant lists still hold CrossFX's CLSID (sorted, deduped).
    pub refs: Vec<String>,
    /// Relevant values that could not be read or had the wrong type.
    pub unreadable: usize,
}

impl ReferenceScan {
    /// Whether zero references were found and every relevant value was readable.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.refs.is_empty() && self.unreadable == 0
    }
}

fn scan_list(
    guid: &str,
    value: &FxValue<Vec<String>>,
    refs: &mut Vec<String>,
    unreadable: &mut usize,
) {
    match value {
        FxValue::Absent => {}
        FxValue::Malformed => *unreadable += 1,
        FxValue::Present(list) => {
            if list
                .iter()
                .any(|entry| entry.trim().eq_ignore_ascii_case(CLSID))
                && !refs.iter().any(|g| g == guid)
            {
                refs.push(guid.to_owned());
            }
        }
    }
}

/// Scan all render endpoints for any reference to CrossFX's CLSID in the EFX/MFX composite and
/// single lists (`,15`, `,7`, `,14`, `,6`). A malformed/unreadable value counts as residue.
#[must_use]
pub fn scan_references(endpoints: &[EndpointSnapshot]) -> ReferenceScan {
    let mut refs = Vec::new();
    let mut unreadable = 0_usize;
    for ep in endpoints {
        scan_list(&ep.guid, &ep.composite_efx, &mut refs, &mut unreadable);
        scan_list(&ep.guid, &ep.single_efx, &mut refs, &mut unreadable);
        scan_list(&ep.guid, &ep.composite_mfx, &mut refs, &mut unreadable);
        scan_list(&ep.guid, &ep.single_mfx, &mut refs, &mut unreadable);
    }
    ReferenceScan { refs, unreadable }
}

/// Whether one endpoint's composite EFX list holds our CLSID (well-formed list only).
#[must_use]
pub fn endpoint_composite_has_clsid(ep: &EndpointSnapshot) -> bool {
    match normalized_list(&ep.composite_efx) {
        Ok(Some(list)) => list_contains_clsid(&list),
        _ => false,
    }
}

/// Whether any snapshot has CrossFX's CLSID in its composite EFX list.
#[must_use]
pub fn any_endpoint_listed(endpoints: &[EndpointSnapshot]) -> bool {
    endpoints.iter().any(endpoint_composite_has_clsid)
}

/// Endpoint GUIDs whose relevant lists hold our CLSID (for the active-session restart check).
#[must_use]
pub fn endpoints_with_reference(endpoints: &[EndpointSnapshot]) -> Vec<String> {
    let mut out = Vec::new();
    for ep in endpoints {
        let lists = [
            &ep.composite_efx,
            &ep.single_efx,
            &ep.composite_mfx,
            &ep.single_mfx,
        ];
        if lists.iter().any(|value| match value {
            FxValue::Present(list) => list.iter().any(|e| e.trim().eq_ignore_ascii_case(CLSID)),
            _ => false,
        }) && !out.contains(&ep.guid)
        {
            out.push(ep.guid.clone());
        }
    }
    out
}

/// `windows_11` check: build `>= WIN11_MIN_BUILD`.
#[must_use]
pub fn is_windows_11(build: Option<u32>) -> bool {
    build.is_some_and(|build| build >= WIN11_MIN_BUILD)
}

/// The compiled-in DLL path: `<ProgramFiles>\CrossFX\crossfx_apo.dll`.
#[must_use]
pub fn dll_path(program_files: &std::path::Path) -> std::path::PathBuf {
    program_files.join(INSTALL_FOLDER).join(DLL_NAME)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::parse_record_id;

    fn endpoint() -> EndpointSnapshot {
        EndpointSnapshot {
            guid: "{11111111-1111-4111-8111-111111111111}".into(),
            friendly_name: "Speakers".into(),
            adapter_name: "Realtek".into(),
            enumerator: "HDAUDIO".into(),
            service: Some("IntcAzAudAddService".into()),
            hardware_ids: vec!["HDAUDIO\\FUNC_01&VEN_10EC".into()],
            compatible_ids: vec![],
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

    fn registered_nothing(_: &str) -> bool {
        false
    }

    #[test]
    fn clean_slot_creates_composite_and_modes() {
        let ep = endpoint();
        let verdict = evaluate_endpoint(&ep, &mut registered_nothing);
        let Verdict::Eligible(plan) = verdict else {
            panic!("expected eligible: {verdict:?}");
        };
        assert_eq!(plan.composite_prior, None);
        assert_eq!(plan.composite_planned, vec![CLSID.to_owned()]);
        assert!(plan.needs_composite_write);
        assert_eq!(plan.modes_planned, Some(vec![MODE_DEFAULT.to_owned()]));
        assert!(plan.needs_modes_write);
        assert!(!plan.already_listed);
    }

    #[test]
    fn composite_present_prepends_and_keeps_modes() {
        let vendor = "{22222222-2222-4222-8222-222222222222}".to_owned();
        let mut ep = endpoint();
        ep.composite_efx = FxValue::Present(vec![vendor.clone()]);
        ep.efx_modes = FxValue::Present(vec![MODE_DEFAULT.to_owned()]);
        let Verdict::Eligible(plan) = evaluate_endpoint(&ep, &mut registered_nothing) else {
            panic!();
        };
        assert_eq!(plan.composite_planned, vec![CLSID.into(), vendor]);
        assert_eq!(plan.modes_planned, None);
        assert!(!plan.needs_modes_write);
        // Already in the list (not first) still needs rewrite to dedup/prepend.
        ep.composite_efx = FxValue::Present(vec![CLSID.into()]);
        let Verdict::Eligible(plan) = evaluate_endpoint(&ep, &mut registered_nothing) else {
            panic!();
        };
        assert!(plan.already_listed);
        assert!(!plan.needs_composite_write);
    }

    #[test]
    fn composite_with_vendor_and_no_modes_is_ineligible() {
        let mut ep = endpoint();
        ep.composite_efx =
            FxValue::Present(vec!["{22222222-2222-4222-8222-222222222222}".to_owned()]);
        assert_eq!(
            evaluate_endpoint(&ep, &mut registered_nothing),
            Verdict::Ineligible {
                reason: "vendor_without_modes"
            }
        );
    }

    #[test]
    fn single_only_obeys_the_copy_bound_and_creates_modes() {
        let vendor = "{22222222-2222-4222-8222-222222222222}".to_owned();
        let mut ep = endpoint();
        ep.single_efx = FxValue::Present(vec![CLSID.to_owned(), vendor.clone()]);
        // Not registered machine-wide -> copy bound fails.
        assert_eq!(
            evaluate_endpoint(&ep, &mut registered_nothing),
            Verdict::Ineligible {
                reason: "copy_bound"
            }
        );
        let mut registered = |cls: &str| cls.eq_ignore_ascii_case(&vendor);
        let Verdict::Eligible(plan) = evaluate_endpoint(&ep, &mut registered) else {
            panic!();
        };
        assert_eq!(plan.composite_prior, None);
        assert_eq!(plan.composite_planned, vec![CLSID.to_owned(), vendor]);
        assert_eq!(plan.modes_planned, Some(vec![MODE_DEFAULT.to_owned()]));
        assert!(!plan.already_listed);
    }

    #[test]
    fn modes_without_default_or_malformed_fail_closed() {
        let mut ep = endpoint();
        ep.efx_modes = FxValue::Present(vec!["{33333333-3333-4333-8333-333333333333}".to_owned()]);
        assert_eq!(
            evaluate_endpoint(&ep, &mut registered_nothing),
            Verdict::Ineligible {
                reason: "no_default_mode"
            }
        );
        ep.efx_modes = FxValue::Malformed;
        assert_eq!(
            evaluate_endpoint(&ep, &mut registered_nothing),
            Verdict::Ineligible {
                reason: "malformed_fx"
            }
        );
        ep = endpoint();
        ep.composite_efx = FxValue::Present(vec!["not-a-guid".into()]);
        assert_eq!(
            evaluate_endpoint(&ep, &mut registered_nothing),
            Verdict::Ineligible {
                reason: "malformed_fx"
            }
        );
    }

    #[test]
    fn empty_and_whitespace_composite_are_treated_as_absent() {
        let mut ep = endpoint();
        ep.composite_efx = FxValue::Present(vec!["   ".into()]);
        let Verdict::Eligible(plan) = evaluate_endpoint(&ep, &mut registered_nothing) else {
            panic!();
        };
        assert_eq!(plan.composite_prior, None);
        ep.composite_efx = FxValue::Present(vec![]);
        let Verdict::Eligible(plan) = evaluate_endpoint(&ep, &mut registered_nothing) else {
            panic!();
        };
        assert_eq!(plan.composite_prior, None);
    }

    #[test]
    fn disable_sysfx_effect_pack_bluetooth_and_bus_gate_eligibility() {
        let mut ep = endpoint();
        ep.disable_sysfx = FxValue::Present(1);
        assert_eq!(
            evaluate_endpoint(&ep, &mut registered_nothing),
            Verdict::Ineligible {
                reason: "enhancements_off"
            }
        );
        ep.disable_sysfx = FxValue::Present(0);
        assert!(matches!(
            evaluate_endpoint(&ep, &mut registered_nothing),
            Verdict::Eligible(_)
        ));
        ep.effect_pack_active = FxValue::Present(true);
        assert_eq!(
            evaluate_endpoint(&ep, &mut registered_nothing),
            Verdict::Ineligible {
                reason: "effect_pack"
            }
        );
        let mut ep = endpoint();
        ep.combined_bluetooth = true;
        assert_eq!(
            evaluate_endpoint(&ep, &mut registered_nothing),
            Verdict::Ineligible {
                reason: "combined_bluetooth"
            }
        );
        let mut ep = endpoint();
        ep.enumerator = "ROOT".into();
        assert_eq!(
            evaluate_endpoint(&ep, &mut registered_nothing),
            Verdict::Ineligible {
                reason: "not_hardware"
            }
        );
        let mut ep = endpoint();
        ep.enumerator = "BTHHFENUM".into();
        assert!(matches!(
            evaluate_endpoint(&ep, &mut registered_nothing),
            Verdict::Eligible(_)
        ));
    }

    #[test]
    fn fxsound_classified_endpoint_is_ineligible() {
        let mut ep = endpoint();
        ep.service = Some("fxvad".into());
        assert_eq!(
            evaluate_endpoint(&ep, &mut registered_nothing),
            Verdict::Ineligible {
                reason: "fxsound_endpoint"
            }
        );
        ep.service = None;
        ep.hardware_ids = vec!["Root\\FXVAD".into()];
        assert_eq!(
            evaluate_endpoint(&ep, &mut registered_nothing),
            Verdict::Ineligible {
                reason: "fxsound_endpoint"
            }
        );
    }

    #[test]
    fn from_installer_table_rows() {
        let base = FromInstallerInput {
            win11: true,
            x64: true,
            sac: false,
            driver_outcome: DriverOutcome::NotRun,
            pnp_fxsound_working: false,
            existing_registration: false,
            removed_by_user: false,
            saved_mode: SavedAudioMode::Auto,
            default_on: true,
        };
        assert_eq!(decide_from_installer(base), FromInstallerAction::Register);
        assert_eq!(
            decide_from_installer(FromInstallerInput {
                saved_mode: SavedAudioMode::Other,
                default_on: true,
                ..base
            }),
            FromInstallerAction::NoopEnsureState
        );
        assert_eq!(
            decide_from_installer(FromInstallerInput {
                saved_mode: SavedAudioMode::Apo,
                default_on: false,
                ..base
            }),
            FromInstallerAction::Register
        );
        assert_eq!(
            decide_from_installer(FromInstallerInput {
                saved_mode: SavedAudioMode::Auto,
                default_on: false,
                ..base
            }),
            FromInstallerAction::NoopEnsureState
        );
        assert_eq!(SavedAudioMode::from_saved(None), SavedAudioMode::Auto);
        assert_eq!(
            SavedAudioMode::from_saved(Some(" auto ".into())),
            SavedAudioMode::Auto
        );
        assert_eq!(
            SavedAudioMode::from_saved(Some("APO".into())),
            SavedAudioMode::Apo
        );
        assert_eq!(
            SavedAudioMode::from_saved(Some("cable".into())),
            SavedAudioMode::Other
        );
        assert_eq!(
            SavedAudioMode::from_saved(Some("fxsound-crossfx".into())),
            SavedAudioMode::Other
        );
        assert_eq!(
            decide_from_installer(FromInstallerInput {
                win11: false,
                ..base
            }),
            FromInstallerAction::NoopUnsupported
        );
        assert_eq!(
            decide_from_installer(FromInstallerInput { x64: false, ..base }),
            FromInstallerAction::NoopUnsupported
        );
        assert_eq!(
            decide_from_installer(FromInstallerInput { sac: true, ..base }),
            FromInstallerAction::NoopUnsupported
        );
        assert_eq!(
            decide_from_installer(FromInstallerInput {
                sac: true,
                existing_registration: true,
                ..base
            }),
            FromInstallerAction::CleanupSac
        );
        for outcome in [
            DriverOutcome::Code(0),
            DriverOutcome::Code(30),
            DriverOutcome::Code(2),
            DriverOutcome::Code(5),
            DriverOutcome::Code(3),
            DriverOutcome::Code(6),
            DriverOutcome::Code(20),
            DriverOutcome::NotRun,
            DriverOutcome::Code(99),
        ] {
            let expected = if outcome.is_working() || outcome.is_fxsound_present() {
                FromInstallerAction::NoopEnsureState
            } else {
                FromInstallerAction::Register
            };
            assert_eq!(
                decide_from_installer(FromInstallerInput {
                    driver_outcome: outcome,
                    ..base
                }),
                expected,
                "{outcome:?}"
            );
        }
        assert_eq!(
            decide_from_installer(FromInstallerInput {
                pnp_fxsound_working: true,
                ..base
            }),
            FromInstallerAction::NoopEnsureState
        );
        assert_eq!(
            decide_from_installer(FromInstallerInput {
                removed_by_user: true,
                ..base
            }),
            FromInstallerAction::NoopEnsureState
        );
        assert_eq!(
            decide_from_installer(FromInstallerInput {
                existing_registration: true,
                removed_by_user: true,
                driver_outcome: DriverOutcome::Code(0),
                ..base
            }),
            FromInstallerAction::Register
        );
        assert_eq!(
            decide_from_installer(FromInstallerInput {
                default_on: false,
                ..base
            }),
            FromInstallerAction::NoopEnsureState
        );
        assert_eq!(
            decide_from_installer(FromInstallerInput {
                default_on: false,
                saved_mode: SavedAudioMode::Apo,
                ..base
            }),
            FromInstallerAction::Register
        );
    }

    #[test]
    fn the_users_choice_is_stronger_than_the_table_but_not_than_the_computer() {
        use FromInstallerAction::{
            CleanupSac, NoopDeclined, NoopEnsureState, NoopUnsupported, Register,
        };
        let due = FromInstallerInput {
            win11: true,
            x64: true,
            sac: false,
            driver_outcome: DriverOutcome::NotRun,
            pnp_fxsound_working: false,
            existing_registration: false,
            removed_by_user: false,
            saved_mode: SavedAudioMode::Auto,
            default_on: true,
        };
        let with_driver = FromInstallerInput {
            driver_outcome: DriverOutcome::Code(0),
            ..due
        };
        let removed = FromInstallerInput {
            removed_by_user: true,
            ..due
        };
        let cable = FromInstallerInput {
            saved_mode: SavedAudioMode::Other,
            ..due
        };
        let existing = FromInstallerInput {
            existing_registration: true,
            ..with_driver
        };
        let win10 = FromInstallerInput {
            win11: false,
            ..due
        };
        let arm = FromInstallerInput { x64: false, ..due };
        let sac = FromInstallerInput { sac: true, ..due };
        let sac_existing = FromInstallerInput {
            existing_registration: true,
            ..sac
        };
        for (input, on, off, keep) in [
            (due, Register, NoopDeclined, NoopEnsureState),
            (with_driver, Register, NoopDeclined, NoopEnsureState),
            (removed, Register, NoopDeclined, NoopEnsureState),
            (cable, Register, NoopDeclined, NoopEnsureState),
            (existing, Register, Register, Register),
            (win10, NoopUnsupported, NoopUnsupported, NoopUnsupported),
            (arm, NoopUnsupported, NoopUnsupported, NoopUnsupported),
            (sac, NoopUnsupported, NoopUnsupported, NoopUnsupported),
            (sac_existing, CleanupSac, CleanupSac, CleanupSac),
        ] {
            assert_eq!(decide_with_choice(input, ItemChoice::On), on, "{input:?}");
            assert_eq!(decide_with_choice(input, ItemChoice::Off), off, "{input:?}");
            assert_eq!(
                decide_with_choice(input, ItemChoice::Keep),
                keep,
                "{input:?}"
            );
            assert_eq!(
                decide_with_choice(input, ItemChoice::Auto),
                decide_from_installer(input)
            );
        }
    }

    #[test]
    fn the_run_start_outcome_resolution_covers_every_driver_code() {
        for code in [30, 0, 2, 5, 3, 6, 20] {
            assert_eq!(
                resolve_driver_outcome(Some(code), Some(100), 100),
                DriverOutcome::Code(code),
                "{code}"
            );
            assert_eq!(
                resolve_driver_outcome(Some(code), Some(101), 100),
                DriverOutcome::Code(code),
                "{code}"
            );
        }
        // A value older than this run's start, missing time or missing outcome is not_run.
        for (outcome, time) in [
            (Some(30), Some(99)),
            (Some(30), None),
            (None, Some(100)),
            (None, None),
            (Some(5), Some(0)),
        ] {
            assert_eq!(
                resolve_driver_outcome(outcome, time, 100),
                DriverOutcome::NotRun,
                "{outcome:?} {time:?}"
            );
        }
        // The resolved working/present outcomes make the due table take the no-op rows.
        for code in [30, 0, 2, 5, 3] {
            let outcome = resolve_driver_outcome(Some(code), Some(100), 100);
            assert!(
                outcome.is_working() || outcome.is_fxsound_present(),
                "{code} must suppress APO registration"
            );
        }
    }

    #[test]
    fn the_due_table_follows_the_core_default_on_constant() {
        assert_eq!(APO_DEFAULT_ON, crossfx_core::apo::APO_DEFAULT_ON);
        let base = FromInstallerInput {
            win11: true,
            x64: true,
            sac: false,
            driver_outcome: DriverOutcome::NotRun,
            pnp_fxsound_working: false,
            existing_registration: false,
            removed_by_user: false,
            saved_mode: SavedAudioMode::Auto,
            default_on: crossfx_core::apo::APO_DEFAULT_ON,
        };
        let expected_auto = if crossfx_core::apo::APO_DEFAULT_ON {
            FromInstallerAction::Register
        } else {
            FromInstallerAction::NoopEnsureState
        };
        assert_eq!(decide_from_installer(base), expected_auto);
        assert_eq!(
            decide_from_installer(FromInstallerInput {
                saved_mode: SavedAudioMode::Apo,
                ..base
            }),
            FromInstallerAction::Register
        );
        assert_eq!(
            decide_from_installer(FromInstallerInput {
                saved_mode: SavedAudioMode::Other,
                ..base
            }),
            FromInstallerAction::NoopEnsureState
        );
    }

    #[test]
    fn residue_scan_finds_refs_and_unreadable_values() {
        let mut ep = endpoint();
        ep.composite_efx = FxValue::Present(vec![CLSID.into()]);
        let scan = scan_references(&[ep.clone()]);
        assert_eq!(scan.refs, vec![ep.guid.clone()]);
        assert_eq!(scan.unreadable, 0);
        ep.single_mfx = FxValue::Malformed;
        let scan = scan_references(&[ep]);
        assert_eq!(scan.unreadable, 1);
        assert!(!scan.is_clean());
    }

    #[test]
    fn pnp_driver_present_requires_classified_working_devnode() {
        let mut ep = endpoint();
        ep.service = Some("fxvad".into());
        assert!(fxvad_driver_present(&[ep.clone()]));
        ep.devnode_working = false;
        assert!(!fxvad_driver_present(&[ep.clone()]));
        ep.devnode_working = true;
        ep.service = Some("IntcAzAudAddService".into());
        assert!(!fxvad_driver_present(&[ep]));
    }

    #[test]
    fn guids_and_constants_match_the_design() {
        assert!(is_braced_guid(CLSID));
        assert!(is_braced_guid(CONTEXT_GUID));
        assert!(is_braced_guid(MODE_DEFAULT));
        assert!(!is_braced_guid(&CLSID[..CLSID.len() - 1]));
        assert!(!is_braced_guid(""));
        assert!(parse_record_id("abcd-0123").is_ok());
        assert_eq!(HARDWARE_ENUMERATORS.len(), 8);
        assert!(!HARDWARE_ENUMERATORS.contains(&"BLUETOOTHLEDEVICE"));
        assert_eq!(NativeArch::X64.name(), "x64");
    }
}
