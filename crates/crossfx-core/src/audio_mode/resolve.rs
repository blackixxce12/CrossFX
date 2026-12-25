//! The resolver: which of the four entries CrossFX runs, and why each one can or cannot run (the
//! selector design §7.4, §7.5, K3; the driver design §4.1, §4.2). One pure function, shared by the
//! engine, the GUI, `--status` and `--self-test` (D16): its inputs are plain facts — no Windows
//! types — gathered by the Windows backend, and its answer is all any of them shows.
//!
//! # Precedence
//!
//! ```text
//! auto:
//!   a working CrossFX-owned FxSound driver, not held by another session  -> fxsound-crossfx
//!   else a working other FxSound/DFX driver, not held                    -> fxsound-other
//!   else apo == usable (no reason) and `default_on`                      -> apo
//!   else a virtual cable                                                 -> cable
//!   else                                                                 -> none (notice E3)
//! explicit X: X if available, else auto without X, with N7; the choice stays saved.
//! ```
//!
//! The APO's facts are the shipped facts of 1.2.0 (rev 4 R4-D42; [`ApoFacts`]): Windows 11 x64,
//! installed edition, console session, Smart App Control, the eligible render endpoints and how
//! they are registered, the enhancements and effect packs, the helper's readable state, and the
//! load evidence. The reason rows are a pure function of them; the settings key and this order do
//! not change.
//!
//! Whether the original FxSound runs is no input: it never changes the mode (the lane stands aside
//! while it runs, and the status says "Waiting…"). A driver that is disabled, has a problem code,
//! has no endpoint or is held by CrossFX in another user's session counts as absent for `auto`;
//! its own reason still tells its state.
//!
//! The resolver never writes the user's choice: an unavailable explicit choice stays saved and
//! comes back when its entry does. It runs at the points the design lists (start, after the
//! endpoints are read, on `SetAudioMode`, on resume, on a console-session change), never on a
//! timer, and only a change of the **effective** entry acts.

use super::AudioMode;

/// One of the selector's four entries, in the owner's order (O9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Entry {
    /// Entry 1, «APO»: CrossFX 1.2's; in 1.1.0 shown, never available.
    Apo,
    /// Entry 2, «Виртуальный кабель».
    Cable,
    /// Entry 3, «Драйвер FxSound (установлен CrossFX)»: the devnode CrossFX's setup installed.
    FxsoundCrossfx,
    /// Entry 4, «Драйвер FxSound (установлен отдельно)»: an FXVAD or DFX devnode CrossFX does not
    /// own — on the owner's PC the original FxSound's.
    FxsoundOther,
}

impl Entry {
    /// The four entries in the order the selector lists them.
    pub const ALL: [Self; 4] = [
        Self::Apo,
        Self::Cable,
        Self::FxsoundCrossfx,
        Self::FxsoundOther,
    ];

    /// The order `auto` tries them in (§7.5): the drivers first — CrossFX's own before another —,
    /// then the APO (never available in 1.1.0), then the cable.
    pub const PRECEDENCE: [Self; 4] = [
        Self::FxsoundCrossfx,
        Self::FxsoundOther,
        Self::Apo,
        Self::Cable,
    ];

    /// The entry's id, as `settings.toml`, `--audio-mode` and `--status` spell it.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Apo => "apo",
            Self::Cable => "cable",
            Self::FxsoundCrossfx => "fxsound-crossfx",
            Self::FxsoundOther => "fxsound-other",
        }
    }

    /// The settings value that chooses this entry.
    #[must_use]
    pub const fn mode(self) -> AudioMode {
        match self {
            Self::Apo => AudioMode::Apo,
            Self::Cable => AudioMode::Cable,
            Self::FxsoundCrossfx => AudioMode::FxsoundCrossfx,
            Self::FxsoundOther => AudioMode::FxsoundOther,
        }
    }

    /// The entry's label, the translation key: its row in the selector, and the name notices N7
    /// and A9 quote (the selector design §7.2). «APO» reads so in every language; «CrossFX» and
    /// «FxSound» are never translated.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Apo => "APO",
            Self::Cable => "Virtual cable",
            Self::FxsoundCrossfx => "FxSound driver (installed by CrossFX)",
            Self::FxsoundOther => "FxSound driver (installed separately)",
        }
    }

    /// Whether the entry is one of the two FxSound-driver lanes.
    #[must_use]
    pub const fn is_driver(self) -> bool {
        matches!(self, Self::FxsoundCrossfx | Self::FxsoundOther)
    }

    const fn index(self) -> usize {
        match self {
            Self::Apo => 0,
            Self::Cable => 1,
            Self::FxsoundCrossfx => 2,
            Self::FxsoundOther => 3,
        }
    }
}

impl std::fmt::Display for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.key())
    }
}

impl AudioMode {
    /// The entry an explicit choice names; `None` for `auto` and for a value this version does not
    /// know, which runs as `auto`.
    #[must_use]
    pub const fn entry(&self) -> Option<Entry> {
        match self {
            Self::Apo => Some(Entry::Apo),
            Self::Cable => Some(Entry::Cable),
            Self::FxsoundCrossfx => Some(Entry::FxsoundCrossfx),
            Self::FxsoundOther => Some(Entry::FxsoundOther),
            Self::Auto | Self::Other(_) => None,
        }
    }
}

/// Why an entry cannot run: the most specific reason, as the status line shows it and N7 quotes it
/// (§7.4 for entries 1 and 2, the driver design §4.1 for entries 3 and 4). The codes are stable
/// snake case, for `--status`; the labels and remedies are the translation tables'.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reason {
    /// Entry 1 in 1.1.0 (§7.4 row 1a): "In development" · «В разработке». No longer produced by
    /// [`ApoFacts`] in 1.2.0; kept in the table for the selector's old wording and audits.
    InDevelopment,
    /// Entry 1: the build ships no APO (`APO_SHIPPED = false`, rev 4 R4-D45).
    NotInThisVersion,
    /// Entry 1: Windows 10 or older ([`crate::apo::WIN11_MIN_BUILD`]).
    Windows10,
    /// Entry 1: Smart App Control is enforcing (state 1).
    SmartAppControl,
    /// Entry 1: no eligible hardware render endpoint exists.
    NoEligibleDevice,
    /// Entry 1: audio enhancements are disabled on every eligible endpoint.
    EnhancementsDisabled,
    /// Entry 1: an effect pack of Windows is active on every eligible endpoint.
    EffectPack,
    /// Entry 1: not registered (the helper has not set it up, or removed it), or the user removed it.
    ApoNotSetUp,
    /// Entry 1: Windows did not load the effect (negative load verdict: heartbeat/watchdog).
    ApoNotLoaded,
    /// Entry 2: "No virtual cable installed".
    NoCable,
    /// Entry 3: the original FxSound is installed, so CrossFX's setup does not install the driver.
    OriginalInstalled,
    /// Entry 3: ARM64, for which no driver is bundled.
    Arm64,
    /// Entry 3: the helper's last install failed (`FxvadOutcome` 12, 13, 20 or 21) and no devnode
    /// of CrossFX's works; the code is the helper's.
    InstallFailed(u32),
    /// Entry 3: `setup.exe` carried the driver and the task was not chosen, or not offered.
    NotInstalled,
    /// Entry 3: the `.msi` carried the driver and its feature is not installed.
    MsiFeatureOff,
    /// Entry 3: this version's installer carried no driver (`FxvadBundled = 0`).
    NoDriverInSetup,
    /// Entry 3: the `.zip` (or any copy that is not the installed one) has no driver.
    ZipEdition,
    /// Entry 3: CrossFX's record had the driver, and it is gone.
    Removed,
    /// Entry 3: the driver CrossFX's setup installed waits for the Windows restart its install
    /// asked for (`FxvadOutcome = 30`, no boot since; R11): neither `removed` nor `not_installed`
    /// while it does (§3.2 item 8). The design's §4.1 has no row for this state yet: the code is
    /// the APO design's word for the same state of its own, and the label is S2's.
    RestartPending,
    /// Entries 3 and 4: the devnode is present with no problem code and no playback endpoint (K3's
    /// "no endpoint"): still arriving, or broken in a way Windows gives no code for. Like
    /// `restart_pending`, a code the design's §4.1 has no row for yet; the label is S2's.
    NoEndpoint,
    /// Entries 3 and 4: the devnode is disabled in Device Manager (problem code 22).
    DisabledDevice,
    /// Entries 3 and 4: the endpoint is disabled in Sound settings.
    DisabledEndpoint,
    /// Entries 3 and 4: another problem code (52, 39, 28…).
    ProblemCode(u32),
    /// Entries 3 and 4: CrossFX in another user's session holds the driver's lane.
    OtherSession,
    /// Entry 4: no FxSound driver from another program is present.
    NoDriver,
    /// Entry 3: another program's FxSound driver is present, so CrossFX does not install its own
    /// beside it (and has none of its own installed).
    OtherDriverPresent,
}

impl Reason {
    /// Every reason, the two that carry a number with 0 in its place: what the translation audit
    /// reads the labels of.
    pub const ALL: [Self; 26] = [
        Self::InDevelopment,
        Self::NotInThisVersion,
        Self::Windows10,
        Self::SmartAppControl,
        Self::NoEligibleDevice,
        Self::EnhancementsDisabled,
        Self::EffectPack,
        Self::ApoNotSetUp,
        Self::ApoNotLoaded,
        Self::NoCable,
        Self::OriginalInstalled,
        Self::Arm64,
        Self::InstallFailed(0),
        Self::NotInstalled,
        Self::MsiFeatureOff,
        Self::NoDriverInSetup,
        Self::ZipEdition,
        Self::Removed,
        Self::RestartPending,
        Self::NoEndpoint,
        Self::DisabledDevice,
        Self::DisabledEndpoint,
        Self::ProblemCode(0),
        Self::OtherSession,
        Self::NoDriver,
        Self::OtherDriverPresent,
    ];

    /// The reason's label, the translation key: one line of the selector's status line, and the
    /// sentence notice N7 quotes as it stands (the selector design §7.4 for entries 1 and 2, the
    /// driver design §4.1 for entries 3 and 4). A label with `%s` takes [`Reason::number`].
    /// `restart_pending` and `no_endpoint` have no row in the designs' tables: their labels are
    /// this module's (the first is the APO's label for the same state of its own).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::InDevelopment => "In development",
            Self::NotInThisVersion => "Not in this version",
            Self::Windows10 => "Windows 11 only",
            Self::SmartAppControl => "Blocked by Windows security",
            Self::NoEligibleDevice => "No device can run CrossFX's effect",
            Self::EnhancementsDisabled => "Audio enhancements are off on every device",
            Self::EffectPack => "An effect pack of Windows is in use",
            Self::ApoNotSetUp => "Not set up yet",
            Self::ApoNotLoaded => "Windows did not load CrossFX's effect",
            Self::NoCable => "No virtual cable installed",
            Self::OriginalInstalled => "Not installed beside the original FxSound",
            Self::Arm64 => "Not available on ARM64 in this version",
            Self::InstallFailed(_) => "Could not be installed (code %s)",
            Self::NotInstalled => "Not installed: tick it in CrossFX's setup",
            Self::MsiFeatureOff => "Not installed: change the .msi installation",
            Self::NoDriverInSetup => "Not in this version's installer",
            Self::ZipEdition => "Only with CrossFX's setup or .msi",
            Self::Removed => "Removed, perhaps with the original FxSound",
            Self::RestartPending => "Starts after Windows restarts",
            Self::NoEndpoint => "No playback device yet",
            Self::DisabledDevice => "Disabled in Device Manager",
            Self::DisabledEndpoint => "Disabled in Sound settings",
            Self::ProblemCode(_) => "Not working (code %s)",
            Self::OtherSession => "In use by CrossFX in another user's session",
            Self::NoDriver => "No FxSound driver from another program",
            Self::OtherDriverPresent => "Another program's FxSound driver is present",
        }
    }

    /// The reason's code, as `--status` writes it.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::InDevelopment => "in_development",
            Self::NotInThisVersion => "not_in_this_version",
            Self::Windows10 => "windows_10",
            Self::SmartAppControl => "smart_app_control",
            Self::NoEligibleDevice => "no_eligible_device",
            Self::EnhancementsDisabled => "enhancements_disabled",
            Self::EffectPack => "effect_pack",
            Self::ApoNotSetUp => "not_set_up",
            Self::ApoNotLoaded => "not_loaded",
            Self::NoCable => "no_cable",
            Self::OriginalInstalled => "original_installed",
            Self::Arm64 => "arm64",
            Self::InstallFailed(_) => "install_failed",
            Self::NotInstalled => "not_installed",
            Self::MsiFeatureOff => "msi_feature_off",
            Self::NoDriverInSetup => "no_driver_in_setup",
            Self::ZipEdition => "zip_edition",
            Self::Removed => "removed",
            Self::RestartPending => "restart_pending",
            Self::NoEndpoint => "no_endpoint",
            Self::DisabledDevice => "disabled_device",
            Self::DisabledEndpoint => "disabled_endpoint",
            Self::ProblemCode(_) => "problem_code",
            Self::OtherSession => "other_session",
            Self::NoDriver => "no_driver",
            Self::OtherDriverPresent => "other_driver_present",
        }
    }

    /// The number a label with `<n>` shows: the helper's exit code, or the problem code.
    #[must_use]
    pub const fn number(self) -> Option<u32> {
        match self {
            Self::InstallFailed(code) | Self::ProblemCode(code) => Some(code),
            _ => None,
        }
    }
}

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

/// What the build and the host say of the APO (rev 4 R4-D42): plain facts read by the Windows
/// backend (registry, COM/DLL presence, EngineState, heartbeat/watchdog) and passed to the one
/// pure resolver. Every field is a fact so tests can vary one condition at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ApoFacts {
    /// This build ships the APO (`APO_SHIPPED`; false for builds without it, and the default).
    pub shipped: bool,
    /// Windows build 22000 or newer (`CurrentBuildNumber`).
    pub windows_11: bool,
    /// Native ARM64 machine.
    pub arm64: bool,
    /// Installed by `setup.exe` or the `.msi` (not the portable `.zip`).
    pub installed: bool,
    /// Smart App Control is enforcing (`VerifiedAndReputablePolicyState == 1`).
    pub smart_app_control: bool,
    /// This CrossFX is not in the active console session.
    pub outside_console: bool,
    /// Number of structurally eligible hardware render endpoints the selector counts (the
    /// helper's hardware/FxSound/combined-Bluetooth/FxProperties/list rules; endpoints in the
    /// `enhancements_off` or `effect_pack` states are counted so those reasons stay reachable).
    pub eligible_endpoints: u32,
    /// COM class, `AudioEngine` entry and the compiled `crossfx_apo.dll` (x64 PE) are present,
    /// and at least one **runnable** eligible endpoint (enhancements on, no active effect pack)
    /// lists our CLSID in composite EFX `,15` with the context key. Disabled or effect-pack
    /// endpoints count only in [`ApoFacts::registration_present`].
    pub registered: bool,
    /// Any CrossFX APO registration or residue exists on the machine, whether or not an endpoint
    /// is currently runnable: COM/DLL/`AudioEngine`, our CLSID listed on an eligible endpoint
    /// (enhancements off or an effect pack included), or the helper's `EngineState\Registered`.
    /// `remove_available` offers «Удалить APO…» on it even when the reason hides `registered`
    /// (`enhancements_disabled`, `effect_pack`, `no_eligible_device`, `not_set_up`).
    pub registration_present: bool,
    /// Every eligible endpoint has `Disable_SysFx = 1`, so none can run the effect.
    pub enhancements_off: bool,
    /// Every eligible endpoint has an active Windows effect pack.
    pub effect_pack: bool,
    /// `EngineState\RemovedByUser = 1` (status only: the user took the APO out).
    pub removed_by_user: bool,
    /// `EngineState` says registered with `RestartPending = 1` for this boot (or it cannot tell).
    pub restart_pending: bool,
    /// Negative load evidence: the engine watchdog saw playback without a fresh Processing
    /// heartbeat, or the registration is broken.
    pub load_failed: bool,
    /// Build constant `APO_DEFAULT_ON` (release gate: E1b, P10, L11).
    pub default_on: bool,
}

impl ApoFacts {
    /// Entry 1's reason, the first row that applies in rev 4 R4-D42's order (with the SEC-1
    /// correction that a held negative load verdict reads `not_loaded` before "not set up yet",
    /// and the D32 correction that a pending restart reads `restart_pending` before either the
    /// load verdict or "not set up yet"): shipped, Windows 11, not ARM64, installed edition,
    /// Smart App Control, console session, an eligible endpoint, audio enhancements on, no
    /// effect pack, restart pending, loaded, set up (registered and not removed by the user);
    /// `None` when usable.
    #[must_use]
    pub const fn reason(self) -> Option<Reason> {
        if !self.shipped {
            return Some(Reason::NotInThisVersion);
        }
        if !self.windows_11 {
            return Some(Reason::Windows10);
        }
        if self.arm64 {
            return Some(Reason::Arm64);
        }
        if !self.installed {
            return Some(Reason::ZipEdition);
        }
        if self.smart_app_control {
            return Some(Reason::SmartAppControl);
        }
        if self.outside_console {
            return Some(Reason::OtherSession);
        }
        if self.eligible_endpoints == 0 {
            return Some(Reason::NoEligibleDevice);
        }
        if self.enhancements_off {
            return Some(Reason::EnhancementsDisabled);
        }
        if self.effect_pack {
            return Some(Reason::EffectPack);
        }
        // A pending restart's registration must not be removed (D32): the selector says
        // Windows will start it after the restart, never "did not load" or "not set up yet".
        if self.restart_pending {
            return Some(Reason::RestartPending);
        }
        // The engine's negative load verdict for this run wins over a registration that path U
        // has just removed: the selector says Windows did not load the effect (not "not set up
        // yet") while `load_failed` holds (TECH-15/SEC-1 correction).
        if self.load_failed {
            return Some(Reason::ApoNotLoaded);
        }
        if !self.registered || self.removed_by_user {
            return Some(Reason::ApoNotSetUp);
        }
        None
    }

    /// Whether `auto` may take the APO's row: usable, and the build's default-on constant set
    /// (E1b, P10, L11).
    #[must_use]
    pub const fn on_by_default(self) -> bool {
        self.reason().is_none() && self.default_on
    }

    /// Whether the host can be set up for the APO (the conditions before registration: the
    /// «Настроить…»/«Восстановить» path E). Does not look at registration, the restart or load.
    #[must_use]
    pub const fn can_install(self) -> bool {
        self.windows_11
            && !self.arm64
            && self.installed
            && !self.smart_app_control
            && !self.outside_console
            && self.eligible_endpoints > 0
            && !self.enhancements_off
            && !self.effect_pack
    }

    /// The selector design's predicate `apo_offer` (notice A11): the host can set the APO up,
    /// the default-on constant is set, and the APO's own state is exactly "not set up yet"
    /// (not a load failure after path U removed it, not a pending restart, and not a removal
    /// the user asked for). **1.2.0 computes this predicate only**: the persistent A11 notice
    /// and tray item are deferred to 1.2.1 (the existing N7 notice and entry 1's «Настроить…»
    /// already cover set-up); UI code must not consume `Resolution.apo_offer` until that patch.
    #[must_use]
    pub const fn offer(self) -> bool {
        self.default_on
            && !self.removed_by_user
            && matches!(self.reason(), Some(Reason::ApoNotSetUp))
    }
}

/// The state of an FxSound-driver devnode that is present (the driver design §4.1, §4.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DriverState {
    /// It works, and no other session's CrossFX holds its lane.
    Working,
    /// It works, but CrossFX in another user's session holds its lane (the lane mutex, §4.7).
    HeldElsewhere,
    /// Disabled in Device Manager (problem code 22).
    DisabledDevice,
    /// Its endpoint is disabled in Sound settings.
    DisabledEndpoint,
    /// Any other problem code: a driver that does not load, for any reason.
    Problem(u32),
    /// Present, with no problem code and no playback endpoint (K3's "no endpoint"): still
    /// arriving, waiting for the restart its install asked for, or broken in a way Windows gives
    /// no code for. Never "absent": a driver that is there is never told as removed or not
    /// installed.
    NoEndpoint,
}

impl DriverState {
    /// The reason a present devnode in this state shows; `None` while it works and is free.
    #[must_use]
    pub const fn reason(self) -> Option<Reason> {
        match self {
            Self::Working => None,
            Self::HeldElsewhere => Some(Reason::OtherSession),
            Self::DisabledDevice => Some(Reason::DisabledDevice),
            Self::DisabledEndpoint => Some(Reason::DisabledEndpoint),
            Self::Problem(code) => Some(Reason::ProblemCode(code)),
            Self::NoEndpoint => Some(Reason::NoEndpoint),
        }
    }
}

/// How this copy of CrossFX was installed (`Edition` under `HKLM\SOFTWARE\CrossFX`, trusted only by
/// an installed `crossfx.exe`; the driver design §3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Edition {
    /// Installed by `setup.exe`.
    Setup,
    /// Installed by the `.msi`.
    Msi,
    /// The `.zip`, or any copy that is not the installed `crossfx.exe` (no edition can be trusted).
    #[default]
    Zip,
}

impl Edition {
    /// The edition this copy runs as: the installers' `Edition` value (`setup`, `msi`, any case)
    /// where it is `trusted` — this is the installed `crossfx.exe` — and [`Edition::Zip`]
    /// otherwise, for any other value and for none. Never inferred from files (D18).
    #[must_use]
    pub fn of(trusted: bool, value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some(value) if trusted && value.eq_ignore_ascii_case("setup") => Self::Setup,
            Some(value) if trusted && value.eq_ignore_ascii_case("msi") => Self::Msi,
            _ => Self::Zip,
        }
    }
}

/// Entry 3's facts: the devnode CrossFX's setup installed, and why there may be none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct CrossfxDriverFacts {
    /// The devnode CrossFX owns (the driver design §3.3's `ownership`), if one is present.
    pub devnode: Option<DriverState>,
    /// The original FxSound is installed (its UpgradeCode is registered).
    pub original_installed: bool,
    /// The machine is ARM64.
    pub arm64: bool,
    /// How this copy was installed.
    pub edition: Edition,
    /// `FxvadBundled = 1`: the installer carried the driver.
    pub bundled: bool,
    /// `FxvadOutcome`, when it is a failure (12, 13, 20, 21): the helper's code.
    pub install_failed: Option<u32>,
    /// CrossFX's record says the driver was installed.
    pub recorded: bool,
    /// The driver CrossFX's setup installed waits for its restart: `FxvadOutcome = 30` and no
    /// Windows boot newer than `FxvadOutcomeTime` (R11). Nothing is decided on it then (A9, N4).
    pub restart_pending: bool,
    /// `FxvadOutcome` as the helper's last install run wrote it, whatever it was: `--status`'s
    /// `fxsound_driver.last_install_outcome` (the driver design §4.10). Nothing is decided on it
    /// here; [`CrossfxDriverFacts::install_failed`] and [`CrossfxDriverFacts::restart_pending`]
    /// are what the resolver reads.
    pub outcome: Option<u32>,
    /// The driver CrossFX's setup installed with "restart pending" (`FxvadOutcome = 30`), and
    /// Windows has booted since: `FxvadOutcomeTime`, the UTC FILETIME of that install. Whether it
    /// then started is what the app's notice N4 asks of the devnode (R11's loss: no working FxSound
    /// driver at any time since that boot gets N4's exit-30 variant, the driver design §4.2,
    /// §4.9); `None` for any other outcome, and while the restart is still pending.
    pub restarted_after: Option<u64>,
    /// The version of the driver CrossFX's helper bound, as its record keeps it
    /// (`InstalledVersion`): what `--status` and the self-test report as `fxsound_driver.version`
    /// (fix round 1 of wave 4, pb17), never this build's pin. `None` without a record, or where it
    /// holds none. Nothing is decided on it.
    pub installed_version: Option<crate::fxvad::DriverVersion>,
    /// That driver's date (`InstalledDate`), likewise.
    pub installed_date: Option<crate::fxvad::DriverDate>,
    /// The user removed the driver or declined it in the installer (`FxvadDeclined = 1` under
    /// `HKLM\SOFTWARE\CrossFX`): no automatic restore and no reminder offer; the manual buttons
    /// stay available.
    pub declined: bool,
}

impl CrossfxDriverFacts {
    /// Entry 3's reason, the most specific first (the driver design §4.1's table); `None` while
    /// it works and is free.
    ///
    /// A devnode that is present tells its own state — unless the helper's last install failed,
    /// whose code says more than the devnode's. With none present, the order is the table's:
    /// the original installed, ARM64, a failed install, then the edition's reasons (the task not
    /// chosen, the `.msi` feature off, no driver in this installer, the `.zip`), and last "removed"
    /// where CrossFX's record had it.
    ///
    /// While the install's restart is pending (`restart_pending`), a devnode with no endpoint yet,
    /// or none at all, reads `restart_pending`: never `removed` or `not_installed` for a driver
    /// that was just installed (§3.2 item 8).
    #[must_use]
    pub const fn reason(&self) -> Option<Reason> {
        match self.devnode {
            Some(DriverState::Working) => None,
            Some(DriverState::HeldElsewhere) => Some(Reason::OtherSession),
            Some(DriverState::NoEndpoint) if self.restart_pending => Some(Reason::RestartPending),
            Some(state) => match self.install_failed {
                Some(code) => Some(Reason::InstallFailed(code)),
                None => state.reason(),
            },
            None => Some(self.absent_reason()),
        }
    }

    const fn absent_reason(&self) -> Reason {
        if self.restart_pending {
            return Reason::RestartPending;
        }
        if self.original_installed {
            return Reason::OriginalInstalled;
        }
        if self.arm64 {
            return Reason::Arm64;
        }
        if let Some(code) = self.install_failed {
            return Reason::InstallFailed(code);
        }
        match self.edition {
            Edition::Zip => Reason::ZipEdition,
            Edition::Setup | Edition::Msi if !self.bundled => Reason::NoDriverInSetup,
            _ if self.recorded => Reason::Removed,
            Edition::Msi => Reason::MsiFeatureOff,
            Edition::Setup => Reason::NotInstalled,
        }
    }
}

/// Everything the resolver decides on: plain facts, no Windows types (§7.5). The Windows backend
/// gathers them on every device change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ModeFacts {
    /// The APO's facts (rev 4 R4-D42): the probe's values and the engine's dynamic load verdict.
    pub apo: ApoFacts,
    /// Entry 3's facts.
    pub crossfx_driver: CrossfxDriverFacts,
    /// Entry 4: the best state among the FXVAD and DFX devnodes CrossFX does not own (any working
    /// and free one makes it [`DriverState::Working`]), or `None` when there is none.
    pub other_driver: Option<DriverState>,
    /// Which driver the devnode behind [`ModeFacts::other_driver`] runs (the one whose state it
    /// is): `--status`'s `fxsound_driver.kind`. `None` with no such devnode, and for an FxSound
    /// endpoint whose devnode the scan did not find (known by its name alone, as 1.0 knew it).
    pub other_kind: Option<crate::fxvad::DriverKind>,
    /// A virtual cable's playback side is present.
    pub cable: bool,
    /// How many cables the microphone could go through: those with a recording side, each counted
    /// once however many playback endpoints lead into it. Nothing is resolved on it; the selector's
    /// microphone line says it.
    pub microphone_cables: u8,
    /// This CrossFX's session is not the active console session (the console rule, the driver
    /// design §4.7): every lane stands aside, entries 3 and 4 read `other_session`, and what is
    /// effective here says nothing of what the user meets in the console session, so nothing is
    /// decided on it ([`a9`]).
    pub outside_console: bool,
}

impl ModeFacts {
    /// `entry`'s reason, or `None` when it can run.
    #[must_use]
    pub const fn reason(&self, entry: Entry) -> Option<Reason> {
        match entry {
            Entry::Apo => self.apo.reason(),
            Entry::Cable if self.cable => None,
            Entry::Cable => Some(Reason::NoCable),
            Entry::FxsoundCrossfx => {
                let c = &self.crossfx_driver;
                if c.devnode.is_none()
                    && self.other_driver.is_some()
                    && !c.restart_pending
                    && !c.original_installed
                    && !c.arm64
                {
                    Some(Reason::OtherDriverPresent)
                } else {
                    c.reason()
                }
            }
            Entry::FxsoundOther => match self.other_driver {
                Some(state) => state.reason(),
                None => Some(Reason::NoDriver),
            },
        }
    }

    /// The entry `auto` takes on these facts, or `None` (notice E3).
    #[must_use]
    pub fn auto(&self) -> Option<Entry> {
        Entry::PRECEDENCE.into_iter().find(|&entry| {
            self.reason(entry).is_none() && (entry != Entry::Apo || self.apo.on_by_default())
        })
    }
}

/// One entry as the selector shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EntryStatus {
    /// Which entry.
    pub entry: Entry,
    /// Why it cannot run; `None` when it is available.
    pub reason: Option<Reason>,
}

impl EntryStatus {
    /// Whether the entry can run.
    #[must_use]
    pub const fn available(&self) -> bool {
        self.reason.is_none()
    }
}

/// An explicit choice that cannot run: notice N7 ("“%1” is unavailable, so CrossFX uses “%2”.
/// %3."), with the entry and its reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Unavailable {
    /// The entry chosen.
    pub entry: Entry,
    /// Why it cannot run: the label N7 quotes as a sentence of its own.
    pub reason: Reason,
}

/// The resolver's answer.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Resolution {
    /// The user's choice as saved: an unknown value verbatim (it runs as `auto`).
    pub chosen: AudioMode,
    /// The entry CrossFX runs, or `None` when there is none (notice E3).
    pub effective: Option<Entry>,
    /// The explicit choice that cannot run, and why (N7); `None` for `auto`, and while the choice
    /// runs.
    pub unavailable: Option<Unavailable>,
    /// The four entries, in the selector's order.
    pub entries: [EntryStatus; 4],
    /// The selector design's `apo_offer` (§7.5): never in 1.1.0. In 1.2.0 it is computed for
    /// `ApoFacts::offer`/status/tests; the A11 persistent notice and tray item are deferred to
    /// 1.2.1 and no UI consumes this field yet.
    pub apo_offer: bool,
    /// The facts it was resolved on: what notice A9's decision ([`a9`]) and the status read beside
    /// it.
    pub facts: ModeFacts,
}

impl Resolution {
    /// `entry`'s status.
    #[must_use]
    pub const fn status(&self, entry: Entry) -> EntryStatus {
        self.entries[entry.index()]
    }
}

/// Resolve the user's choice `chosen` on `facts` (§7.5): `auto`'s precedence, or the explicit entry
/// when it can run, else `auto` without it, with N7. Pure; never changes the choice.
#[must_use]
pub fn resolve(chosen: &AudioMode, facts: &ModeFacts) -> Resolution {
    let entries = Entry::ALL.map(|entry| EntryStatus {
        entry,
        reason: facts.reason(entry),
    });
    let explicit = chosen.chosen().entry();
    let unavailable = explicit.and_then(|entry| {
        facts
            .reason(entry)
            .map(|reason| Unavailable { entry, reason })
    });
    let effective = match explicit {
        Some(entry) if unavailable.is_none() => Some(entry),
        // "Auto without X": X cannot run, so `auto` would not take it anyway.
        _ => facts.auto(),
    };
    Resolution {
        chosen: chosen.clone(),
        effective,
        unavailable,
        entries,
        apo_offer: facts.apo.offer(),
        facts: *facts,
    }
}

/// Notice A9's decision at a start with a 1.0 settings file (D34), made by [`a9`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum A9 {
    /// Nothing is decided at this start, and no key is written: the driver CrossFX's setup
    /// installed still waits for its restart (`FxvadOutcome = 30`, no boot since), or this CrossFX
    /// is outside the console session.
    Undecided,
    /// Decided: CrossFX runs what 1.0 would have run (the key becomes `checked`).
    Checked,
    /// Decided: shown once, "CrossFX 1.1 now uses “%s” instead of “%s”." (the key becomes `shown`).
    Show {
        /// The entry CrossFX runs now.
        now: Entry,
        /// The entry 1.0 would have run.
        before: Entry,
    },
}

/// What 1.0 ran on these facts without the driver CrossFX's setup installed — 1.0 had no driver to
/// install: FxSound's driver if one worked (its name rule took any), else a cable, else nothing.
const fn one_zero_choice(facts: &ModeFacts) -> Option<Entry> {
    if matches!(facts.other_driver, Some(DriverState::Working)) {
        Some(Entry::FxsoundOther)
    } else if facts.cable {
        Some(Entry::Cable)
    } else {
        None
    }
}

/// Notice A9 (D34), for a start whose settings file came from 1.0 and has not decided it yet (the
/// A9 key, S3's, is absent): shown once when the effective entry differs from what 1.0 would have
/// run on the same facts without the driver CrossFX's setup installed. 1.0 treated both FxSound
/// lanes as one mode, "the driver", so in 1.1.0 this fires exactly when a 1.0 cable user meets
/// entry 3 with no other working FxSound/DFX driver: the upgrade's driver task moved them. A start
/// while that driver waits for its restart, or outside the console session — where the drivers read
/// `other_session` and every lane stands aside — decides nothing ([`A9::Undecided`]).
#[must_use]
pub fn a9(resolution: &Resolution, facts: &ModeFacts) -> A9 {
    if facts.crossfx_driver.restart_pending || facts.outside_console {
        return A9::Undecided;
    }
    let family = |entry: Entry| if entry.is_driver() { None } else { Some(entry) };
    match (resolution.effective, one_zero_choice(facts)) {
        (Some(now), Some(before)) if family(now) != family(before) => A9::Show { now, before },
        _ => A9::Checked,
    }
}

/// What is known about the selected microphone for the APO-mode capture path (design rev 4
/// §6.3 D31, plan W12-D): pure facts, resolved beside the mode selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SelectedMicrophone {
    /// No microphone selected for CrossFX's microphone processing.
    None,
    /// The selected microphone is not eligible for the capture APO (reason code such as
    /// `vendor_effects`, `effect_pack`, `enhancements_off`, `device_format`, `ineligible`).
    Ineligible {
        /// Short endpoint reason code.
        reason: &'static str,
    },
    /// The selected microphone is eligible; `registered` whether its list currently holds the
    /// capture CLSID.
    Eligible {
        /// Whether the capture APO is already registered on it.
        registered: bool,
    },
}

/// Facts the microphone-path resolver decides on (no Windows types).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MicApoFacts {
    /// A virtual cable with a recording side is installed.
    pub cable_installed: bool,
    /// Windows 11 (build >= 22000) host.
    pub windows_11: bool,
    /// Native ARM64 machine (the capture APO is x64 only).
    pub arm64: bool,
    /// Installed `setup.exe` / `.msi` copy (the portable `.zip` never registers).
    pub installed: bool,
    /// Smart App Control is enforcing (state 1): unsigned APO cannot load.
    pub smart_app_control: bool,
    /// APO mode is effective right now (the render resolver chose it); outside APO mode the
    /// microphone uses the ordinary lane/cable and the capture APO is never a public path.
    pub apo_effective: bool,
    /// The user's chosen sound mode is APO (`audio_mode = apo`) even while the render effect is
    /// still being set up or waits for a restart: the microphone setup path must still work so
    /// path E can register render and capture together (`not_set_up` reason, never engaged).
    pub apo_chosen: bool,
    /// The build's `mic_apo` constant.
    pub mic_apo: crate::apo::MicApo,
    /// CrossFX's microphone processing is switched on.
    pub input_enabled: bool,
    /// The selected microphone and its eligibility.
    pub selected: SelectedMicrophone,
    /// PC-sound-in-mic mixing is on (no lane mix point exists in the capture APO path).
    pub pc_sound_in_mic: bool,
}

/// Whether this build and host support the capture APO at all (system eligibility only):
/// the build ships it (`MIC_APO != None`), Windows 11, native x64 (not ARM64), an installed copy,
/// and Smart App Control is not enforcing. Cable installation and the selected microphone are
/// separate facts ([`resolve_mic_path`]).
#[must_use]
pub const fn capture_apo_system_supported(facts: &MicApoFacts) -> bool {
    facts.mic_apo.shipped()
        && facts.windows_11
        && !facts.arm64
        && facts.installed
        && !facts.smart_app_control
}

/// Whether `selected` is an eligible microphone for the capture APO, and whether it is already
/// registered. Reasons that are not an allowed `not_set_up`/`not_registered` eligibility (vendor
/// effects, ineligible, device format, enhancements off, effect pack, malformed values) return
/// `None`: the UI must not promise the APO or hide the virtual-cable remedy for them.
#[must_use]
pub const fn capture_microphone_eligible(selected: SelectedMicrophone) -> Option<bool> {
    match selected {
        SelectedMicrophone::Eligible { registered } => Some(registered),
        SelectedMicrophone::None | SelectedMicrophone::Ineligible { .. } => None,
    }
}

/// Which microphone path APO mode takes (D31).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MicApoPath {
    /// A virtual cable is installed: the WASAPI microphone lane through it (the cable wins).
    Cable,
    /// No cable, Windows 11, `mic_apo != none`, microphone processing on, selected eligible
    /// microphone (registered or `not_set_up`): the capture APO "CrossFX microphone".
    Apo,
    /// Not processed in APO mode, with the honest reason code (`needs_cable`, `input_off`,
    /// `mic_apo_none`, `windows_10`, `not_set_up`, or the microphone's endpoint reason).
    None {
        /// Short reason code.
        reason: &'static str,
    },
}

/// Resolve the microphone path in APO mode (D31): the cable wins whenever it is installed;
/// otherwise the capture APO when every condition holds; otherwise `None` with the reason.
#[must_use]
pub const fn resolve_mic_path(facts: &MicApoFacts) -> MicApoPath {
    if facts.cable_installed {
        return MicApoPath::Cable;
    }
    if !facts.windows_11 {
        return MicApoPath::None {
            reason: "windows_10",
        };
    }
    if matches!(facts.mic_apo, crate::apo::MicApo::None) {
        return MicApoPath::None {
            reason: "mic_apo_none",
        };
    }
    if facts.arm64 {
        return MicApoPath::None { reason: "arm64" };
    }
    if !facts.installed {
        return MicApoPath::None {
            reason: "not_installed",
        };
    }
    if facts.smart_app_control {
        return MicApoPath::None {
            reason: "smart_app_control",
        };
    }
    if !facts.apo_effective {
        if !facts.apo_chosen {
            return MicApoPath::None {
                reason: "lane_mode",
            };
        }
        // APO is chosen but its render effect is not effective yet (set up pending or a restart
        // pending): never engage the capture APO now, but report the selected microphone's
        // set-up state honestly so the microphone pane offers the set-up action.
        if !facts.input_enabled {
            return MicApoPath::None {
                reason: "input_off",
            };
        }
        if facts.pc_sound_in_mic {
            return MicApoPath::None {
                reason: "pc_sound_in_mic",
            };
        }
        return MicApoPath::None {
            reason: match facts.selected {
                SelectedMicrophone::None => "needs_cable",
                SelectedMicrophone::Ineligible { reason } => reason,
                SelectedMicrophone::Eligible { .. } => "not_set_up",
            },
        };
    }
    if !facts.input_enabled {
        return MicApoPath::None {
            reason: "input_off",
        };
    }
    // PC-sound-in-mic has no mix point in the capture APO path (the APO sees only the microphone
    // and Windows' input-only reference): while it is on, the capture APO is not used; the
    // feature requires the cable/lane path, with this honest reason.
    if facts.pc_sound_in_mic {
        return MicApoPath::None {
            reason: "pc_sound_in_mic",
        };
    }
    match facts.selected {
        SelectedMicrophone::None => MicApoPath::None {
            reason: "needs_cable",
        },
        SelectedMicrophone::Ineligible { reason } => MicApoPath::None { reason },
        SelectedMicrophone::Eligible { registered: false } => MicApoPath::None {
            reason: "not_set_up",
        },
        SelectedMicrophone::Eligible { registered: true } => MicApoPath::Apo,
    }
}

/// PC-sound-in-mic policy in the capture APO path (plan §3.2 / theme ж): the capture APO has no
/// lane/output mix point, so when the feature is on the path requires the cable/lane; the
/// capture APO is not used for mixing. This predicate is true when the cable must win instead of
/// the capture APO, with the honest reason `pc_sound_in_mic`.
#[must_use]
pub const fn mic_path_pc_sound_requires_cable(facts: &MicApoFacts) -> bool {
    facts.pc_sound_in_mic
}

/// One of the two microphone input entries (1.2.1): APO for the microphone or a virtual cable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputEntry {
    /// "APO" (`apo`), as the entry of the Audio output tab is called: the capture APO in Windows' audio engine.
    Apo,
    /// "Virtual cable" (`cable`): the ordinary microphone lane through a virtual cable.
    Cable,
}

impl InputEntry {
    /// Both entries in the selector's order.
    pub const ALL: [Self; 2] = [Self::Apo, Self::Cable];

    /// The stable key used by `--status` and the settings.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Apo => "apo",
            Self::Cable => "cable",
        }
    }

    /// The input choice that names this entry explicitly.
    #[must_use]
    pub fn mode(self) -> crate::audio_mode::AudioInputMode {
        match self {
            Self::Apo => crate::audio_mode::AudioInputMode::Apo,
            Self::Cable => crate::audio_mode::AudioInputMode::Cable,
        }
    }

    /// The entry's English label (a translation key) on the Audio input tab. Both tabs call the
    /// mode "APO": the tab says which sound it is about. A text that stands outside the tabs must
    /// say so itself ("APO for the microphone").
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Apo => "APO",
            Self::Cable => "Virtual cable",
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Apo => 0,
            Self::Cable => 1,
        }
    }
}

impl std::fmt::Display for InputEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.key())
    }
}

/// Why an audio input entry cannot run now. Separate from the output [`Reason`] so the two
/// vocabularies stay independent; the codes are stable snake case for `--status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputReason {
    /// APO: the selected eligible microphone is not registered yet.
    NotSetUp,
    /// APO: registration waits for an Audiosrv restart.
    RestartPending,
    /// APO: Windows did not load CrossFX's capture effect.
    NotLoaded,
    /// APO: Windows 10 or older.
    Windows10,
    /// APO: native ARM64.
    Arm64,
    /// APO: only the installed setup program or `.msi` can register it.
    NotInstalled,
    /// APO: Smart App Control is enforcing.
    SmartAppControl,
    /// APO: this CrossFX runs outside the active console session.
    OtherSession,
    /// APO: this build has no capture APO.
    MicApoNone,
    /// Cable: no virtual cable is installed.
    NoCable,
    /// Cable: the only installed cable is held by the output lane (a second is needed).
    NeedsSecondCable,
    /// Cable: another program holds the virtual cable.
    CableInUse,
    /// APO: audio enhancements are off on the selected microphone.
    EnhancementsOff,
    /// APO: the selected microphone has its maker's own effects enabled.
    VendorEffects,
    /// APO: a Windows effect pack is active on the selected microphone.
    EffectPack,
    /// APO: the microphone's format is outside what the capture APO accepts.
    DeviceFormat,
    /// APO: the selected microphone is not a device the capture APO can use.
    Ineligible,
    /// Microphone processing is switched off (`input_enabled = false`).
    InputOff,
    /// APO: no microphone is selected.
    NoMicrophone,
    /// APO: "Your PC's sound along with the microphone" is on and needs the cable/lane path.
    PcSoundInMic,
}

impl InputReason {
    /// Every reason; the audit reads their labels.
    pub const ALL: [Self; 20] = [
        Self::NotSetUp,
        Self::RestartPending,
        Self::NotLoaded,
        Self::Windows10,
        Self::Arm64,
        Self::NotInstalled,
        Self::SmartAppControl,
        Self::OtherSession,
        Self::MicApoNone,
        Self::NoCable,
        Self::NeedsSecondCable,
        Self::CableInUse,
        Self::EnhancementsOff,
        Self::VendorEffects,
        Self::EffectPack,
        Self::DeviceFormat,
        Self::Ineligible,
        Self::InputOff,
        Self::NoMicrophone,
        Self::PcSoundInMic,
    ];

    /// The reason's stable snake-case code (`--status`, `--watch`).
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::NotSetUp => "not_set_up",
            Self::RestartPending => "restart_pending",
            Self::NotLoaded => "not_loaded",
            Self::Windows10 => "windows_10",
            Self::Arm64 => "arm64",
            Self::NotInstalled => "not_installed",
            Self::SmartAppControl => "smart_app_control",
            Self::OtherSession => "other_session",
            Self::MicApoNone => "mic_apo_none",
            Self::NoCable => "no_cable",
            Self::NeedsSecondCable => "needs_second_cable",
            Self::CableInUse => "cable_in_use",
            Self::EnhancementsOff => "enhancements_off",
            Self::VendorEffects => "vendor_effects",
            Self::EffectPack => "effect_pack",
            Self::DeviceFormat => "device_format",
            Self::Ineligible => "ineligible",
            Self::InputOff => "input_off",
            Self::NoMicrophone => "no_microphone",
            Self::PcSoundInMic => "pc_sound_in_mic",
        }
    }

    /// The label, a translation key (English text).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::NotSetUp => "Not set up yet",
            Self::RestartPending => "Starts after Windows restarts",
            Self::NotLoaded => "Windows did not load CrossFX's effect",
            Self::Windows10 => "Windows 11 only",
            Self::Arm64 => "Not available on ARM64 in this version",
            Self::NotInstalled => "Only with CrossFX's setup or .msi",
            Self::SmartAppControl => "Blocked by Windows security",
            Self::OtherSession => "In use by CrossFX in another user's session",
            Self::MicApoNone => "Not in this version",
            Self::NoCable => "No virtual cable installed",
            Self::NeedsSecondCable => "Needs a second cable",
            Self::CableInUse => "The virtual cable is in use by another program",
            Self::EnhancementsOff => "Audio enhancements are off",
            Self::VendorEffects => "Has the maker's own effects",
            Self::EffectPack => "An effect pack of Windows is in use",
            Self::DeviceFormat => "Format outside 8–384 kHz, 1–8 channels",
            Self::Ineligible => "Not a device CrossFX's effect can use",
            Self::InputOff => "Microphone processing is off",
            Self::NoMicrophone => "No microphone is selected.",
            Self::PcSoundInMic => "PC's sound with the microphone is on; it needs a virtual cable",
        }
    }

    /// Whether the reason is the selected microphone's, so that another one may do. The cable's
    /// path never gives one of these.
    #[must_use]
    pub const fn is_of_the_microphone(self) -> bool {
        matches!(
            self,
            Self::EnhancementsOff
                | Self::VendorEffects
                | Self::EffectPack
                | Self::DeviceFormat
                | Self::Ineligible
                | Self::NoMicrophone
        )
    }

    /// The reason for an endpoint's short ineligibility code, falling back to `ineligible`.
    #[must_use]
    pub const fn from_endpoint_code(code: &str) -> Self {
        match code.as_bytes() {
            b"vendor_effects" => Self::VendorEffects,
            b"effect_pack" => Self::EffectPack,
            b"enhancements_off" => Self::EnhancementsOff,
            b"device_format" | b"unsupported_format" => Self::DeviceFormat,
            _ => Self::Ineligible,
        }
    }
}

impl std::fmt::Display for InputReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

/// Facts the input resolver decides on (no Windows types).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InputFacts {
    /// A virtual cable with a recording side is installed.
    pub cable_installed: bool,
    /// A cable is free for the input lane right now (not taken by the output lane or the user).
    pub cable_free: bool,
    /// The output lane holds the only cable (or its twin), so a second cable is needed.
    pub output_claims_cable: bool,
    /// Another program holds the virtual cable.
    pub cable_in_use: bool,
    /// The output path is APO (effective, or chosen while being set up / waiting for a restart),
    /// which keeps 1.2.0's `auto` choice of the capture APO.
    pub output_apo: bool,
    /// Windows 11 host.
    pub windows_11: bool,
    /// Native ARM64 host.
    pub arm64: bool,
    /// Installed setup program or `.msi` copy.
    pub installed: bool,
    /// Smart App Control is enforcing.
    pub smart_app_control: bool,
    /// This CrossFX runs outside the active console session.
    pub outside_console: bool,
    /// The build's capture APO constant.
    pub mic_apo: crate::apo::MicApo,
    /// Microphone processing is switched on.
    pub input_enabled: bool,
    /// The selected microphone and its eligibility.
    pub selected: SelectedMicrophone,
    /// PC-sound-in-mic is on (no mix point exists in the capture APO path).
    pub pc_sound_in_mic: bool,
    /// A capture registration waits for an Audiosrv restart.
    pub restart_pending: bool,
    /// Negative load verdict for the capture effect.
    pub load_failed: bool,
    /// A capture registration (COM, list or pending) exists for the input APO.
    pub capture_registered: bool,
    /// A capture registration is pending its Audiosrv restart.
    pub capture_pending: bool,
}

impl Default for InputFacts {
    fn default() -> Self {
        Self {
            cable_installed: false,
            cable_free: false,
            output_claims_cable: false,
            cable_in_use: false,
            output_apo: false,
            windows_11: false,
            arm64: false,
            installed: false,
            smart_app_control: false,
            outside_console: false,
            mic_apo: crate::apo::MicApo::None,
            input_enabled: false,
            selected: SelectedMicrophone::None,
            pc_sound_in_mic: false,
            restart_pending: false,
            load_failed: false,
            capture_registered: false,
            capture_pending: false,
        }
    }
}

/// Whether this build and host support the capture APO at all (system eligibility only).
#[must_use]
pub const fn input_capture_system_supported(facts: &InputFacts) -> bool {
    facts.mic_apo.shipped()
        && facts.windows_11
        && !facts.arm64
        && facts.installed
        && !facts.smart_app_control
        && !facts.outside_console
}

/// The resolved microphone path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputPath {
    /// The ordinary microphone lane through a virtual cable.
    Cable,
    /// The capture APO "CrossFX microphone".
    Apo,
    /// No microphone path now, with the honest reason.
    None(InputReason),
}

impl InputPath {
    /// The stable key (`cable`, `apo` or `none`).
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Cable => "cable",
            Self::Apo => "apo",
            Self::None(_) => "none",
        }
    }

    /// The reason of `None`, or `None` for a running path.
    #[must_use]
    pub const fn reason(self) -> Option<InputReason> {
        match self {
            Self::None(reason) => Some(reason),
            Self::Cable | Self::Apo => None,
        }
    }
}

/// One input entry as the selector shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InputEntryStatus {
    /// Which entry.
    pub entry: InputEntry,
    /// Why it cannot run; `None` when available.
    pub reason: Option<InputReason>,
}

impl InputEntryStatus {
    /// Whether the entry can run.
    #[must_use]
    pub const fn available(&self) -> bool {
        self.reason.is_none()
    }
}

/// An explicit input choice that cannot run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InputUnavailable {
    /// The entry chosen.
    pub entry: InputEntry,
    /// Why it cannot run.
    pub reason: InputReason,
}

/// The input resolver's answer.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InputResolution {
    /// The user's saved choice (unknown values verbatim).
    pub chosen: crate::audio_mode::AudioInputMode,
    /// The entry the input path actually uses now.
    pub effective: Option<InputEntry>,
    /// The entry a set-up action is aimed at (the capture APO when not set up yet).
    pub intended: Option<InputEntry>,
    /// An explicit choice that cannot run and fell back to `auto` without it.
    pub unavailable: Option<InputUnavailable>,
    /// Both entries with their availability and reason.
    pub entries: [InputEntryStatus; 2],
    /// The resolved path and its reason for `None`.
    pub path: InputPath,
    /// The facts it was resolved on.
    pub facts: InputFacts,
}

impl InputResolution {
    /// `entry`'s status.
    #[must_use]
    pub const fn status(&self, entry: InputEntry) -> InputEntryStatus {
        self.entries[entry.index()]
    }

    /// Whether the microphone goes through the APO, or would but for what stands in its way: the
    /// question is then which microphone can have it, not whether there is a cable. With the
    /// microphone switched off it is what choosing one would lead to: that is how it is switched
    /// on again.
    #[must_use]
    pub fn wants_the_apo(&self) -> bool {
        if self.path == InputPath::None(InputReason::InputOff) {
            let on = InputFacts {
                input_enabled: true,
                ..self.facts
            };
            return resolve_input(&self.chosen, &on).wants_the_apo();
        }
        self.effective == Some(InputEntry::Apo)
            || self.intended == Some(InputEntry::Apo)
            || matches!(self.path, InputPath::None(reason) if reason.is_of_the_microphone())
    }

    /// Whether the capture APO is registered or pending (for the Remove APO action).
    #[must_use]
    pub const fn capture_registered(&self) -> bool {
        self.facts.capture_registered || self.facts.capture_pending
    }
}

fn input_cable_reason(facts: &InputFacts) -> Option<InputReason> {
    if facts.cable_free {
        return None;
    }
    if facts.cable_installed {
        if facts.cable_in_use {
            // A cable exists and is occupied: even if the output claims another one, telling
            // the user to install a second cable would be wrong.
            Some(InputReason::CableInUse)
        } else if facts.output_claims_cable {
            Some(InputReason::NeedsSecondCable)
        } else {
            Some(InputReason::CableInUse)
        }
    } else {
        Some(InputReason::NoCable)
    }
}

fn input_apo_reason(facts: &InputFacts) -> Option<InputReason> {
    if matches!(facts.mic_apo, crate::apo::MicApo::None) {
        return Some(InputReason::MicApoNone);
    }
    if !facts.windows_11 {
        return Some(InputReason::Windows10);
    }
    if facts.arm64 {
        return Some(InputReason::Arm64);
    }
    if !facts.installed {
        return Some(InputReason::NotInstalled);
    }
    if facts.smart_app_control {
        return Some(InputReason::SmartAppControl);
    }
    if facts.outside_console {
        return Some(InputReason::OtherSession);
    }
    if facts.pc_sound_in_mic {
        return Some(InputReason::PcSoundInMic);
    }
    match facts.selected {
        SelectedMicrophone::None => Some(InputReason::NoMicrophone),
        SelectedMicrophone::Ineligible { reason } => Some(InputReason::from_endpoint_code(reason)),
        SelectedMicrophone::Eligible { registered: false } => Some(InputReason::NotSetUp),
        SelectedMicrophone::Eligible { registered: true } => None,
    }
}

fn input_overlay(facts: &InputFacts, base: InputReason) -> InputReason {
    if facts.restart_pending
        && matches!(
            base,
            InputReason::NotSetUp | InputReason::RestartPending | InputReason::NotLoaded
        )
    {
        InputReason::RestartPending
    } else if facts.load_failed && matches!(base, InputReason::NotSetUp | InputReason::NotLoaded) {
        InputReason::NotLoaded
    } else {
        base
    }
}

#[allow(clippy::too_many_lines)]
/// Resolve the audio input choice on `facts` (1.2.1):
/// - `auto` keeps 1.2.0: a free cable wins; otherwise, only when the output is APO, an eligible
///   registered microphone uses the capture APO and an eligible unregistered one is the set-up
///   target; a non-APO output without a free cable leaves the input unprocessed with the cable
///   reason. No capture APO registration is ever automatic.
/// - explicit `apo` is independent of the output and of an installed cable: it wins when the
///   capture APO is available; an unregistered/not-loaded/pending eligible microphone stays the
///   target with its honest state (no cable fallback); a genuinely unavailable APO falls back
///   to `auto` without the APO and reports `unavailable`.
/// - explicit `cable` needs a free cable; otherwise it reports `unavailable` and leaves the path
///   `none`, with no APO fallback.
/// - `input_enabled = false` always resolves to `none(input_off)`.
#[must_use]
pub fn resolve_input(
    chosen: &crate::audio_mode::AudioInputMode,
    facts: &InputFacts,
) -> InputResolution {
    let saved = chosen.clone();
    let chosen = chosen.chosen();
    let cable_reason = input_cable_reason(facts);
    let apo_reason = input_apo_reason(facts);
    let apo_entry_reason = match apo_reason {
        Some(base) => Some(input_overlay(facts, base)),
        None => {
            if facts.restart_pending {
                Some(InputReason::RestartPending)
            } else if facts.load_failed {
                Some(InputReason::NotLoaded)
            } else {
                None
            }
        }
    };
    let entries = [
        InputEntryStatus {
            entry: InputEntry::Apo,
            reason: apo_entry_reason,
        },
        InputEntryStatus {
            entry: InputEntry::Cable,
            reason: cable_reason,
        },
    ];
    let mut effective = None;
    let mut intended = None;
    let mut unavailable = None;
    let mut path: InputPath;
    match chosen {
        crate::audio_mode::AudioInputMode::Cable => {
            if let Some(reason) = cable_reason {
                unavailable = Some(InputUnavailable {
                    entry: InputEntry::Cable,
                    reason,
                });
                path = InputPath::None(reason);
            } else {
                effective = Some(InputEntry::Cable);
                path = InputPath::Cable;
            }
        }
        crate::audio_mode::AudioInputMode::Apo => match apo_reason {
            None => {
                let overlay = if facts.restart_pending {
                    Some(InputReason::RestartPending)
                } else if facts.load_failed {
                    Some(InputReason::NotLoaded)
                } else {
                    None
                };
                if let Some(reason) = overlay {
                    intended = Some(InputEntry::Apo);
                    path = InputPath::None(reason);
                } else {
                    effective = Some(InputEntry::Apo);
                    path = InputPath::Apo;
                }
            }
            Some(InputReason::NotSetUp) => {
                let reason = input_overlay(facts, InputReason::NotSetUp);
                intended = Some(InputEntry::Apo);
                path = InputPath::None(reason);
            }
            Some(reason) => {
                unavailable = Some(InputUnavailable {
                    entry: InputEntry::Apo,
                    reason,
                });
                // Fall back to `auto` without the APO: a free cable if there is one.
                if cable_reason.is_none() {
                    effective = Some(InputEntry::Cable);
                    path = InputPath::Cable;
                } else {
                    path = InputPath::None(cable_reason.unwrap_or(InputReason::NoCable));
                }
            }
        },
        _ => {
            // `auto` (and unknown values, normalised above).
            if cable_reason.is_none() {
                effective = Some(InputEntry::Cable);
                path = InputPath::Cable;
            } else if facts.output_apo {
                match apo_reason {
                    None => {
                        let overlay = if facts.restart_pending {
                            Some(InputReason::RestartPending)
                        } else if facts.load_failed {
                            Some(InputReason::NotLoaded)
                        } else {
                            None
                        };
                        if let Some(reason) = overlay {
                            intended = Some(InputEntry::Apo);
                            path = InputPath::None(reason);
                        } else {
                            effective = Some(InputEntry::Apo);
                            path = InputPath::Apo;
                        }
                    }
                    Some(InputReason::NotSetUp) => {
                        let reason = input_overlay(facts, InputReason::NotSetUp);
                        intended = Some(InputEntry::Apo);
                        path = InputPath::None(reason);
                    }
                    Some(reason) => {
                        path = InputPath::None(reason);
                    }
                }
            } else {
                path = InputPath::None(cable_reason.unwrap_or(InputReason::NoCable));
            }
        }
    }
    if !facts.input_enabled {
        // The choice stays saved; the path is off and no setup/registration is due, so an
        // explicit choice's unavailability is not reported while processing is switched off.
        path = InputPath::None(InputReason::InputOff);
        effective = None;
        intended = None;
        unavailable = None;
    }
    InputResolution {
        chosen: saved,
        effective,
        intended,
        unavailable,
        entries,
        path,
        facts: *facts,
    }
}

#[cfg(test)]
mod mic_path_tests {
    use super::*;
    use crate::apo::MicApo;

    fn facts() -> MicApoFacts {
        MicApoFacts {
            cable_installed: false,
            windows_11: true,
            arm64: false,
            installed: true,
            smart_app_control: false,
            apo_effective: true,
            apo_chosen: true,
            mic_apo: MicApo::Default,
            input_enabled: true,
            selected: SelectedMicrophone::Eligible { registered: true },
            pc_sound_in_mic: false,
        }
    }

    #[test]
    fn cable_wins_and_other_paths_report_honest_reasons() {
        assert_eq!(
            resolve_mic_path(&MicApoFacts {
                cable_installed: true,
                ..facts()
            }),
            MicApoPath::Cable
        );
        assert_eq!(resolve_mic_path(&facts()), MicApoPath::Apo);
        assert_eq!(
            resolve_mic_path(&MicApoFacts {
                selected: SelectedMicrophone::Ineligible {
                    reason: "vendor_effects"
                },
                ..facts()
            }),
            MicApoPath::None {
                reason: "vendor_effects"
            }
        );
        assert_eq!(
            resolve_mic_path(&MicApoFacts {
                selected: SelectedMicrophone::Eligible { registered: false },
                ..facts()
            }),
            MicApoPath::None {
                reason: "not_set_up"
            }
        );
        assert_eq!(
            resolve_mic_path(&MicApoFacts {
                mic_apo: MicApo::None,
                ..facts()
            }),
            MicApoPath::None {
                reason: "mic_apo_none"
            }
        );
        assert_eq!(
            resolve_mic_path(&MicApoFacts {
                input_enabled: false,
                ..facts()
            }),
            MicApoPath::None {
                reason: "input_off"
            }
        );
        assert_eq!(
            resolve_mic_path(&MicApoFacts {
                windows_11: false,
                ..facts()
            }),
            MicApoPath::None {
                reason: "windows_10"
            }
        );
        for (edit, reason) in [
            (
                MicApoFacts {
                    arm64: true,
                    ..facts()
                },
                "arm64",
            ),
            (
                MicApoFacts {
                    installed: false,
                    ..facts()
                },
                "not_installed",
            ),
            (
                MicApoFacts {
                    smart_app_control: true,
                    ..facts()
                },
                "smart_app_control",
            ),
        ] {
            assert_eq!(resolve_mic_path(&edit), MicApoPath::None { reason });
            assert!(!capture_apo_system_supported(&edit));
        }
        assert!(!capture_apo_system_supported(&MicApoFacts {
            mic_apo: MicApo::None,
            ..facts()
        }));
        // APO chosen but not effective yet (set-up pending): the eligible microphone reports its
        // set-up state, never engaged; outside APO mode (neither chosen nor effective) it is the
        // ordinary lane.
        let chosen_only = MicApoFacts {
            apo_effective: false,
            apo_chosen: true,
            ..facts()
        };
        assert_eq!(
            resolve_mic_path(&chosen_only),
            MicApoPath::None {
                reason: "not_set_up"
            }
        );
        assert!(capture_apo_system_supported(&chosen_only));
        let lane_mode = MicApoFacts {
            apo_effective: false,
            apo_chosen: false,
            ..facts()
        };
        assert_eq!(
            resolve_mic_path(&lane_mode),
            MicApoPath::None {
                reason: "lane_mode"
            }
        );
        assert_eq!(
            resolve_mic_path(&MicApoFacts {
                apo_effective: false,
                apo_chosen: true,
                selected: SelectedMicrophone::Eligible { registered: true },
                ..facts()
            }),
            MicApoPath::None {
                reason: "not_set_up"
            }
        );
        assert!(capture_apo_system_supported(&facts()));
        assert_eq!(
            capture_microphone_eligible(SelectedMicrophone::Eligible { registered: false }),
            Some(false)
        );
        assert_eq!(
            capture_microphone_eligible(SelectedMicrophone::Ineligible {
                reason: "vendor_effects"
            }),
            None
        );
        // PC-sound-in-mic: blocked in the capture APO path with the honest reason; the cable
        // still wins.
        let pc_sound = MicApoFacts {
            pc_sound_in_mic: true,
            ..facts()
        };
        assert_eq!(
            resolve_mic_path(&pc_sound),
            MicApoPath::None {
                reason: "pc_sound_in_mic"
            }
        );
        assert!(mic_path_pc_sound_requires_cable(&pc_sound));
        assert_eq!(
            resolve_mic_path(&MicApoFacts {
                cable_installed: true,
                ..pc_sound
            }),
            MicApoPath::Cable
        );
    }
}

#[cfg(test)]
mod tests;
