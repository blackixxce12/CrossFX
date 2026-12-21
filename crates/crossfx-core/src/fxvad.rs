//! FxSound LLC's driver, "FxSound Audio Enhancer" (`fxvad`), and its predecessors (DFX): what
//! CrossFX knows about them, in one place shared by the app, the self-test and the elevated helper
//! `crossfx-driver-setup.exe` (driver design rev 3, §3.3, §4.3; rev 2 §3.3, §4.3).
//!
//! Pure: nothing here reads the machine. The callers read the facts — the configuration manager's
//! properties of an endpoint's devnode, the record under [`RECORD_KEY`], CrossFX's tag on the
//! devnode — and hand them over as plain data, so the rules are tested against facts written out by
//! hand.
//!
//! # Which devnode is FxSound's ([`classify`])
//!
//! Service first, ids second, names last. The bound service is what Windows runs for the devnode,
//! so it is the strongest fact: `FXVAD` is the FxSound driver, `DFX12`, `DFX11_1` and `DFX11_0`
//! the DFX drivers before it. A devnode with no service bound (no driver installed yet, or one that
//! failed) is known by its hardware and compatible ids, compared without regard to case, as Windows
//! compares them: `Root\FXVAD` and `*FXVAD` from `fxvad.inf`, `*DFX12`, `*DFX11_1` and `*DFX11_0`
//! from the DFX INFs. Only where neither says anything do the names decide, by the rule CrossFX 1.0
//! used for every endpoint ("fxsound audio enhancer" or "dfx audio enhancer" in the endpoint's or
//! its adapter's name, never on a bus where a device names itself).
//!
//! # Whose devnode it is ([`ownership`])
//!
//! CrossFX's when its record and its tag say so — or, where the tag cannot be read, when the
//! record's instance id, the exact spelling CrossFX writes (`ROOT\FXVAD`, which FxSound never
//! writes) and the devnode's first-install time all agree. Every other FxSound or DFX devnode is
//! another program's: the original FxSound's, or one of the other programs that ship the same
//! driver. The wording never says "by the original FxSound" for that reason. The helper and the app
//! call the same function, so they never disagree about a device, and the helper never removes one
//! this function does not call CrossFX's.
//!
//! No FxSound endpoint GUID is pinned anywhere (AGENTS.md §6): FxSound re-creates its endpoint with
//! a new id when it reinstalls its device, so whatever CrossFX keeps about an FxSound endpoint is
//! found again through [`classify`] and [`ownership`] at read time.

use std::cmp::Ordering;
use std::fmt;

// ---- the driver's own names -----------------------------------------------------------------

/// The bound service of an FxSound driver devnode (`DEVPKEY_Device_Service`), and what it is.
pub const SERVICES: [(&str, DriverKind); 4] = [
    ("FXVAD", DriverKind::Fxvad),
    ("DFX12", DriverKind::Dfx),
    ("DFX11_1", DriverKind::Dfx),
    ("DFX11_0", DriverKind::Dfx),
];

/// The hardware and compatible ids the FxSound and DFX INFs match, and what each is: `fxvad.inf`
/// (x64, x86, ARM64 and the Windows 7 build: `Root\%DEV_NAME%,*%DEV_NAME%` with `DEV_NAME =
/// "FXVAD"`), `dfx12x64.inf`, `dfx11_1x64.inf` and `dfx11_0x64.inf` (`*%DEV_NAME%` only). Compared
/// without regard to case.
pub const DEVICE_IDS: [(&str, DriverKind); 5] = [
    (r"Root\FXVAD", DriverKind::Fxvad),
    ("*FXVAD", DriverKind::Fxvad),
    ("*DFX12", DriverKind::Dfx),
    ("*DFX11_1", DriverKind::Dfx),
    ("*DFX11_0", DriverKind::Dfx),
];

/// The substrings of an endpoint's or its adapter's name, in lower case, that name the FxSound
/// driver: "FxSound Audio Enhancer", and "DFX Audio Enhancer", the name it had before
/// (`sndDevices.h:52`). The last fallback of [`classify`], and CrossFX 1.0's only rule.
pub const DRIVER_NAMES: [(&str, DriverKind); 2] = [
    ("fxsound audio enhancer", DriverKind::Fxvad),
    ("dfx audio enhancer", DriverKind::Dfx),
];

/// The hardware id CrossFX's helper writes on the devnode it creates (driver design D4). FxSound
/// writes `Root\FXVAD` on x64 and `root\fxvad` on ARM64 (`fxdevcon.cpp`, `DfxInstall.cpp:556`);
/// ids compare without regard to case for Windows, but this exact spelling is part of
/// [`ownership`]'s fallback test, which is why it differs from FxSound's.
pub const HARDWARE_ID: &str = r"ROOT\FXVAD";

/// The UpgradeCode every FxSound release registers with Windows Installer (1.2.16.0, 1.2.17.0 and
/// the 1.2.18.0 beta alike): the product half of the helper's "FxSound is installed" check
/// (driver design §3.2 item 1).
pub const FXSOUND_UPGRADE_CODE: &str = "{1CA2081B-0D5A-41DF-86E8-2788204CE340}";

/// One product of [`FXSOUND_UPGRADE_CODE`] (from `MsiEnumRelatedProducts`), asked in the machine
/// context (`MsiGetProductInfoExW(…, MSIINSTALLCONTEXT_MACHINE, "State")`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MachineRegistration {
    /// Registered per machine.
    Registered,
    /// Not in the machine context (`ERROR_UNKNOWN_PRODUCT`): a per-user registration.
    NotPerMachine,
    /// The query failed with this Windows error.
    Failed(u32),
}

impl MachineRegistration {
    /// The machine-context query's return code: `ERROR_SUCCESS` (0) or `ERROR_MORE_DATA` (234)
    /// mean registered per machine, `ERROR_UNKNOWN_PRODUCT` (1605) means not per machine, anything
    /// else is a failure.
    #[must_use]
    pub const fn from_answer(answer: u32) -> Self {
        match answer {
            0 | 234 => Self::Registered,
            1605 => Self::NotPerMachine,
            code => Self::Failed(code),
        }
    }
}

/// Windows Installer's answer for [`FXSOUND_UPGRADE_CODE`] (existence only), the one rule the
/// elevated helper (its "FxSound is installed" product half, driver design §3.2 item 1) and the
/// engine (its "the original is installed" fact) share.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProductQuery {
    /// A product of the UpgradeCode is registered per machine.
    Installed,
    /// None is.
    NotInstalled,
    /// The query failed, with its Windows error: counts as installed (fail closed).
    Failed(u32),
    /// A product of the UpgradeCode is registered only per user — which an unprivileged program
    /// can do, while FxSound's own installer is per-machine: counted as not installed, and
    /// reported as a fact.
    PerUserOnly,
}

impl ProductQuery {
    /// Whether this answer counts as FxSound installed: registered per machine, or the query
    /// failed (fail closed). Per-user registrations alone do not count.
    #[must_use]
    pub const fn installed(self) -> bool {
        !matches!(self, Self::NotInstalled | Self::PerUserOnly)
    }
}

/// The answer from the related products' machine-context registrations: only a per-machine
/// registration counts as FxSound installed; an enumeration or a query that failed counts as
/// installed (fail closed); per-user registrations alone do not count.
#[must_use]
pub fn product_query(
    enumeration_error: Option<u32>,
    related: &[MachineRegistration],
) -> ProductQuery {
    if let Some(code) = enumeration_error {
        return ProductQuery::Failed(code);
    }
    if related.is_empty() {
        return ProductQuery::NotInstalled;
    }
    if related.contains(&MachineRegistration::Registered) {
        return ProductQuery::Installed;
    }
    if let Some(MachineRegistration::Failed(code)) = related
        .iter()
        .find(|r| matches!(r, MachineRegistration::Failed(_)))
    {
        return ProductQuery::Failed(*code);
    }
    ProductQuery::PerUserOnly
}

// ---- what CrossFX bundles -------------------------------------------------------------------

/// The source FxSound LLC published for the driver: fxsound2/fxsound-driver at this tag. The
/// shipped binary was built by FxSound LLC in 2021 and predates the tag (driver design §12), so
/// nothing may call the tag the binary's exact source.
pub const SOURCE_TAG: &str = "v14.1.0.0";

/// The commit [`SOURCE_TAG`] points at.
pub const SOURCE_COMMIT: &str = "2771cd2836a9dd8a3948bba9e0ecf02a8370c52c";

/// The driver CrossFX's setup bundles for one architecture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bundled {
    /// `Arch` in the record: `x64`.
    pub arch: &'static str,
    /// The INF's `DriverVer` version.
    pub version: DriverVersion,
    /// The INF's `DriverVer` date, as ISO 8601.
    pub date: &'static str,
}

/// The bundled driver per architecture: x64 only (driver design §2.9; ARM64 entries come with an
/// ARM64 build). The manifest test (T-U1, package W1) ties these to `manifest.toml`.
pub const BUNDLED: [Bundled; 1] = [Bundled {
    arch: "x64",
    version: DriverVersion([14, 1, 0, 0]),
    date: "2021-03-17",
}];

/// The bundled driver for `arch` (`x64`), if CrossFX bundles one for it.
#[must_use]
pub fn bundled_for(arch: &str) -> Option<Bundled> {
    BUNDLED
        .iter()
        .copied()
        .find(|b| b.arch.eq_ignore_ascii_case(arch))
}

// ---- the record -----------------------------------------------------------------------------

/// The write-ahead record of what CrossFX's helper did, `HKLM\SOFTWARE\CrossFX\Fxvad` in the 64-bit
/// view. Only the elevated helper writes it, under a protected DACL (SYSTEM and Administrators full
/// control, Users read); the app and `--self-test` read it unelevated. It exists only while CrossFX
/// owns something.
pub const RECORD_KEY: &str = r"SOFTWARE\CrossFX\Fxvad";

/// The installers' key beside the record, `HKLM\SOFTWARE\CrossFX`: the edition values and the
/// helper's last outcome ([`EDITION`], [`FXVAD_BUNDLED`], [`FXVAD_OUTCOME`],
/// [`FXVAD_OUTCOME_TIME`]), which outlive the record.
pub const INSTALL_KEY: &str = r"SOFTWARE\CrossFX";

/// `Edition` (SZ) under [`INSTALL_KEY`]: `setup` or `msi`, written by the installer that installed
/// CrossFX and trusted only by an installed `crossfx.exe` (driver design §3.1, D18).
pub const EDITION: &str = "Edition";
/// `FxvadBundled` (DWORD) under [`INSTALL_KEY`]: 1 when the installer carried the driver, else 0.
pub const FXVAD_BUNDLED: &str = "FxvadBundled";
/// `FxvadOutcome` (DWORD) under [`INSTALL_KEY`]: the helper's exit code at the end of its last
/// `install` run, success or not (driver design §3.2 item 8). Where the helper left none for the
/// run (it never started, or was refused before its place check), the installers record
/// [`OUTCOME_INSTALLER_FAILED`] themselves.
pub const FXVAD_OUTCOME: &str = "FxvadOutcome";
/// `FxvadOutcomeTime` (QWORD) under [`INSTALL_KEY`]: the UTC FILETIME at the end of that run.
pub const FXVAD_OUTCOME_TIME: &str = "FxvadOutcomeTime";
/// `FxvadDeclined` (DWORD) under [`INSTALL_KEY`]: 1 when the user removed the FxSound driver
/// CrossFX installed, declined it in the installer, or the installer left it out: no automatic
/// restore on an upgrade, no reminder offer, and the manual buttons stay available. The helper
/// sets it on a removal, the installers write it when they leave the driver out, and a successful
/// install clears it to 0. Absent or 0 means no such choice is recorded.
pub const FXVAD_DECLINED: &str = "FxvadDeclined";

/// The helper's exit code for "installed; the endpoint appears after a restart" (driver design
/// §3.2 item 8): `FxvadOutcome = 30` counts as a working install until the next boot shows
/// otherwise.
pub const OUTCOME_RESTART_PENDING: u32 = 30;

/// The helper's exit codes that are a failed install (driver design §3.2 item 8, §4.1's
/// `install_failed`): 12 (a package file refused), 13, 20 and 21.
pub const OUTCOME_FAILURES: [u32; 4] = [12, 13, 20, 21];

/// What an installer records as `FxvadOutcome` when the helper left no outcome for its run: the
/// helper's own exit 20, "failed and rolled back, nothing left" (fix round 2 of wave 3a, R2).
///
/// The helper writes the outcome at the end of every run that passes its place check, so a helper
/// that never started (Smart App Control, security software) or was refused before that check
/// (exit 10) leaves none, and entry 3 would show nothing of the failed step. The setup program and
/// the `.msi` (its `FxvadOutcomeEnsure`) write this code then, so that `install_failed` reads it.
pub const OUTCOME_INSTALLER_FAILED: u32 = 20;

/// `FxvadOutcome` as entry 3's `install_failed` reads it: the code when it is a failure.
#[must_use]
pub fn install_failed(outcome: Option<u32>) -> Option<u32> {
    outcome.filter(|code| OUTCOME_FAILURES.contains(code))
}

/// Whether the helper wrote an outcome for the `.msi`'s run that started at `run_start` (a UTC
/// FILETIME, its immediate `FxvadRunInit`): there is one, and its time is not older than the run's
/// start. An older value is an earlier run's, and a missing outcome or time says the helper wrote
/// nothing, in which case the package records [`OUTCOME_INSTALLER_FAILED`] itself (R2).
#[must_use]
pub fn run_wrote_outcome(outcome: Option<u32>, outcome_time: Option<u64>, run_start: u64) -> bool {
    outcome.is_some() && outcome_time.is_some_and(|time| time >= run_start)
}

/// Whether the driver CrossFX's setup installed still waits for its restart (R11): `FxvadOutcome`
/// is [`OUTCOME_RESTART_PENDING`] and Windows has not booted since `FxvadOutcomeTime` (`boot`, the
/// FILETIME the running Windows booted at). Without the outcome's time nothing can be said to
/// wait; without the boot time the restart is taken to be still due.
#[must_use]
pub fn restart_pending(outcome: Option<u32>, outcome_time: Option<u64>, boot: Option<u64>) -> bool {
    if outcome != Some(OUTCOME_RESTART_PENDING) {
        return false;
    }
    match (outcome_time, boot) {
        (Some(written), Some(boot)) => boot <= written,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// The install whose restart has come (R11): `FxvadOutcomeTime` where `FxvadOutcome` is
/// [`OUTCOME_RESTART_PENDING`] and Windows has booted since (`boot` newer than it) — the install
/// whose driver should now run, and whose failure to is R11's loss (the driver design §4.2). `None`
/// for any other outcome, without the outcome's time, and while [`restart_pending`] holds.
#[must_use]
pub fn restarted_after(
    outcome: Option<u32>,
    outcome_time: Option<u64>,
    boot: Option<u64>,
) -> Option<u64> {
    match (outcome, outcome_time, boot) {
        (Some(OUTCOME_RESTART_PENDING), Some(written), Some(boot)) if boot > written => {
            Some(written)
        }
        _ => None,
    }
}

/// Whether the `.msi`'s run that started at `run_start` (a UTC FILETIME, its immediate
/// `FxvadRunInit`) ended its driver step with [`OUTCOME_RESTART_PENDING`], so that the package
/// asks Windows Installer for a restart at its end (driver design rev 3 §3.5 item 5, open point
/// 6): `FxvadOutcome` is 30 and `FxvadOutcomeTime` is not older than the run's start. An older
/// value is an earlier run's — this run's helper did not run, or wrote nothing (refused before
/// its place was checked) —, and a missing one says nothing.
#[must_use]
pub fn restart_after_run(outcome: Option<u32>, outcome_time: Option<u64>, run_start: u64) -> bool {
    outcome == Some(OUTCOME_RESTART_PENDING) && outcome_time.is_some_and(|time| time >= run_start)
}

/// The record's value names (driver design rev 2 §3.3, plus `DefaultsRestore` and `DefaultsUser`
/// of rev 3 §3.2 item 9).
pub mod value {
    /// DWORD: the record's version, [`super::RECORD_VERSION`]. Readers accept any value ≥ 1.
    pub const RECORD_VERSION: &str = "RecordVersion";
    /// SZ: a GUID made when CrossFX creates a devnode, kept for that devnode's life; also the tag's
    /// pid 2.
    pub const RECORD_ID: &str = "RecordId";
    /// SZ: `Installing`, `Updating`, `Installed` or `RebootPending`.
    pub const STATE: &str = "State";
    /// SZ: row 11 only: `Created`, `Registered`, `Tagged` or `Installed`.
    pub const DEVNODE_STEP: &str = "DevnodeStep";
    /// SZ: the devnode's instance id, `ROOT\MEDIA\0001`, written before the devnode is registered.
    pub const DEVICE_INSTANCE_ID: &str = "DeviceInstanceId";
    /// SZ: [`super::HARDWARE_ID`], as written.
    pub const HARDWARE_ID: &str = "HardwareId";
    /// MULTI_SZ: one [`super::PackageEntry`] per package a run staged or found.
    pub const PACKAGES: &str = "Packages";
    /// SZ: the driver bound before the run (`InfPath;version;date`).
    pub const PREVIOUS: &str = "Previous";
    /// SZ: the bundled driver's version.
    pub const BUNDLED_VERSION: &str = "BundledVersion";
    /// SZ: the bundled driver's date.
    pub const BUNDLED_DATE: &str = "BundledDate";
    /// SZ: `x64`.
    pub const ARCH: &str = "Arch";
    /// SZ: the version of the driver bound after the install, which may be newer than the bundle.
    pub const INSTALLED_VERSION: &str = "InstalledVersion";
    /// SZ: its date.
    pub const INSTALLED_DATE: &str = "InstalledDate";
    /// SZ: the devnode's `DEVPKEY_Device_InstallDate`, as [`super::filetime_to_iso`] writes it.
    pub const DEVICE_INSTALL_DATE: &str = "DeviceInstallDate";
    /// SZ: the devnode's `DEVPKEY_Device_DriverInfPath`.
    pub const DEVICE_DRIVER_INF_PATH: &str = "DeviceDriverInfPath";
    /// SZ: the devnode's `DEVPKEY_Device_FirstInstallDate`, as [`super::filetime_to_iso`] writes
    /// it: part of [`super::ownership`]'s fallback test.
    pub const DEVICE_FIRST_INSTALL_DATE: &str = "DeviceFirstInstallDate";
    /// MULTI_SZ: the FXVAD and DFX devnodes and staged packages `plan` saw before the install.
    pub const FOUND_BEFORE: &str = "FoundBefore";
    /// SZ: [`super::SOURCE_TAG`].
    pub const SOURCE_TAG: &str = "SourceTag";
    /// SZ: [`super::SOURCE_COMMIT`].
    pub const SOURCE_COMMIT: &str = "SourceCommit";
    /// MULTI_SZ: the three default render roles read before the install,
    /// [`super::DefaultsBefore`].
    pub const DEFAULTS_BEFORE: &str = "DefaultsBefore";
    /// SZ: `pending` or `done`, [`super::DefaultsRestore`].
    pub const DEFAULTS_RESTORE: &str = "DefaultsRestore";
    /// SZ: the SID of the user the setup was run for; absent where no user account can be named.
    pub const DEFAULTS_USER: &str = "DefaultsUser";
    /// MULTI_SZ: the roles ([`super::Role::key`]) the first installation's run found on the new
    /// endpoint after its settle window — the helper's last-run report for `plan --json` and the
    /// owner's T-M1 (driver design §3.2 item 9). Written by the helper only; the engine never reads
    /// it.
    pub const DEFAULTS_MOVED: &str = "DefaultsMoved";
    /// MULTI_SZ: of those, the roles the helper put back and read back on their old device.
    pub const DEFAULTS_RESTORED: &str = "DefaultsRestored";
    /// SZ: `CrossFX <version>`.
    pub const INSTALLED_BY: &str = "InstalledBy";
    /// SZ: ISO 8601 UTC.
    pub const INSTALLED_AT: &str = "InstalledAt";
}

/// The record version this CrossFX writes. Writers never lower it.
pub const RECORD_VERSION: u32 = 1;

// ---- the tag --------------------------------------------------------------------------------

/// A GUID as Windows lays it out, without Windows' types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Guid {
    /// The first 32 bits.
    pub data1: u32,
    /// The next 16.
    pub data2: u16,
    /// The next 16.
    pub data3: u16,
    /// The last 64, in order.
    pub data4: [u8; 8],
}

impl fmt::Display for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let d = self.data4;
        write!(
            f,
            "{{{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}}}",
            self.data1, self.data2, self.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]
        )
    }
}

/// CrossFX's own DEVPROPKEY category for its tag on the devnode its helper creates: generated
/// once, on 2026-11-30, and fixed for good. The tag is self-describing, so a later CrossFX can
/// adopt and clean up the device when the record is gone. Only administrators can write a device's
/// properties.
pub const TAG_CATEGORY: Guid = Guid {
    data1: 0x80ee_8085,
    data2: 0xea11,
    data3: 0x4706,
    data4: [0x85, 0xcc, 0x23, 0xd4, 0xfc, 0xf0, 0x05, 0x97],
};

/// The tag's property ids in [`TAG_CATEGORY`] (pid ≥ 2, as custom device properties require).
pub mod tag_pid {
    /// SZ: the record's `RecordId`.
    pub const RECORD_ID: u32 = 2;
    /// SZ: `CrossFX <version>` that created the devnode.
    pub const CREATED_BY: u32 = 3;
    /// FILETIME: the install time.
    pub const INSTALL_TIME: u32 = 4;
    /// STRING_LIST: `Packages`, as in the record.
    pub const PACKAGES: u32 = 5;
    /// SZ: the bundled INF's SHA-256 (of the placed CRLF bytes).
    pub const INF_SHA256: u32 = 6;
    /// SZ: `Arch`.
    pub const ARCH: u32 = 7;
    /// UINT32: 1 — created by CrossFX.
    pub const CREATED_BY_CROSSFX: u32 = 8;
    /// FILETIME: the devnode's `FirstInstallDate`, as read once the device was installed.
    pub const FIRST_INSTALL_DATE: u32 = 9;
    /// SZ: "kept at uninstall" and the time, written by `forget`.
    pub const KEPT_AT_UNINSTALL: u32 = 10;
}

// ---- classification -------------------------------------------------------------------------

/// Which of FxSound LLC's drivers a devnode runs: today's FxSound driver or a DFX one before it.
/// Both are one virtual device to CrossFX's lanes; the interface labels the DFX one "DFX".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DriverKind {
    /// "FxSound Audio Enhancer", service `FXVAD`.
    Fxvad,
    /// "DFX Audio Enhancer", services `DFX12`, `DFX11_1`, `DFX11_0`.
    Dfx,
}

/// What a classification rests on, strongest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Basis {
    /// The devnode's bound service.
    Service,
    /// Its hardware or compatible ids.
    DeviceId,
    /// The endpoint's or its adapter's name: CrossFX 1.0's rule.
    Name,
}

/// A devnode found to run one of FxSound LLC's drivers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Classification {
    /// Which driver.
    pub kind: DriverKind,
    /// On what fact.
    pub basis: Basis,
}

/// The facts [`classify`] decides on, as the caller read them. Every fact may be missing: a
/// property the configuration manager would not give is `None` or empty.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeviceFacts<'a> {
    /// The devnode's `DEVPKEY_Device_Service`; `None` (or empty) when no service is bound or it
    /// could not be read.
    pub service: Option<&'a str>,
    /// Its `DEVPKEY_Device_HardwareIds`.
    pub hardware_ids: &'a [String],
    /// Its `DEVPKEY_Device_CompatibleIds`.
    pub compatible_ids: &'a [String],
    /// The endpoint's `PKEY_Device_FriendlyName`.
    pub friendly_name: &'a str,
    /// The endpoint's `PKEY_DeviceInterface_FriendlyName`, its adapter.
    pub adapter_name: &'a str,
    /// Whether the endpoint is on a bus where a device names itself (USB, HD Audio, Bluetooth…):
    /// its names then prove nothing.
    pub on_hardware_bus: bool,
}

/// The kind a bound service names, if it is one of FxSound LLC's.
#[must_use]
pub fn service_kind(service: &str) -> Option<DriverKind> {
    let service = service.trim();
    SERVICES
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(service))
        .map(|&(_, kind)| kind)
}

/// The kind a hardware or compatible id names, if it is one of FxSound LLC's.
#[must_use]
pub fn device_id_kind(id: &str) -> Option<DriverKind> {
    let id = id.trim();
    DEVICE_IDS
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(id))
        .map(|&(_, kind)| kind)
}

/// The kind an endpoint's names give by CrossFX 1.0's rule, if any.
#[must_use]
pub fn name_kind(friendly_name: &str, adapter_name: &str) -> Option<DriverKind> {
    let friendly = friendly_name.to_lowercase();
    let adapter = adapter_name.to_lowercase();
    DRIVER_NAMES
        .iter()
        .find(|(name, _)| friendly.contains(name) || adapter.contains(name))
        .map(|&(_, kind)| kind)
}

/// Whether, and on what, a devnode is one of FxSound LLC's drivers (module docs).
///
/// A bound service decides alone: one of [`SERVICES`] is that driver, any other service is not an
/// FxSound driver whatever the ids and names say. With no service bound the ids decide, and only
/// where they name none of [`DEVICE_IDS`] do the names, and never on a hardware bus.
#[must_use]
pub fn classify(facts: &DeviceFacts<'_>) -> Option<Classification> {
    if let Some(service) = facts.service.map(str::trim).filter(|s| !s.is_empty()) {
        return service_kind(service).map(|kind| Classification {
            kind,
            basis: Basis::Service,
        });
    }
    if let Some(kind) = facts
        .hardware_ids
        .iter()
        .chain(facts.compatible_ids)
        .find_map(|id| device_id_kind(id))
    {
        return Some(Classification {
            kind,
            basis: Basis::DeviceId,
        });
    }
    if facts.on_hardware_bus {
        return None;
    }
    name_kind(facts.friendly_name, facts.adapter_name).map(|kind| Classification {
        kind,
        basis: Basis::Name,
    })
}

// ---- ownership ------------------------------------------------------------------------------

/// Whose an FxSound driver devnode is: entry 3 or entry 4 of the sound-mode selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ownership {
    /// CrossFX's setup created it: «Драйвер FxSound (установлен CrossFX)».
    CrossFx,
    /// Any other program's — the original FxSound's or another that ships the same driver:
    /// «Драйвер FxSound (установлен отдельно)».
    Other,
}

/// What CrossFX's tag on a devnode holds, as far as [`ownership`] needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tag {
    /// pid 2, the `RecordId`.
    pub record_id: Option<String>,
    /// pid 8 = 1.
    pub created_by_crossfx: bool,
    /// pid 9, the devnode's `FirstInstallDate` as a FILETIME.
    pub first_install_date: Option<u64>,
}

/// The tag as the caller found it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum TagRead {
    /// Read: some or all of its properties.
    Read(Tag),
    /// The devnode's properties were readable and no tag is there.
    #[default]
    Absent,
    /// The tag could not be read: a standard user where Users cannot read custom properties.
    Unreadable,
}

/// A devnode, as far as [`ownership`] needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Devnode {
    /// The device instance id, `ROOT\MEDIA\0001`.
    pub instance_id: String,
    /// `DEVPKEY_Device_HardwareIds`, in order: only the first one counts, spelled exactly.
    pub hardware_ids: Vec<String>,
    /// `DEVPKEY_Device_FirstInstallDate` as a FILETIME, which driver updates never change.
    pub first_install_date: Option<u64>,
    /// CrossFX's tag on it.
    pub tag: TagRead,
}

/// What [`ownership`] needs of the record: its `RecordId`, `DeviceInstanceId` and
/// `DeviceFirstInstallDate`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecordKeys {
    /// `RecordId`.
    pub record_id: String,
    /// `DeviceInstanceId`.
    pub device_instance_id: String,
    /// `DeviceFirstInstallDate` as a FILETIME; `None` before E6 wrote it.
    pub device_first_install_date: Option<u64>,
}

/// Whether CrossFX owns `devnode` (driver design rev 2 §3.3, D7), given the record if there is one.
///
/// - **With a record:** owned when the devnode's instance id is the record's and either (a) the
///   tag's `RecordId` is the record's, or (b) no tag can be read (absent or unreadable), the first
///   hardware id is exactly [`HARDWARE_ID`] (case-sensitive: FxSound writes `Root\FXVAD` and
///   `root\fxvad`) and the devnode's `FirstInstallDate` is the recorded one — which a devnode
///   another program creates later at a freed instance id does not have.
/// - **Without one:** owned when the tag says CrossFX created the devnode and its
///   `FirstInstallDate` is the devnode's.
/// - Otherwise not. A missing fact never counts as agreeing.
#[must_use]
pub fn ownership(record: Option<&RecordKeys>, devnode: &Devnode) -> Ownership {
    let owned = match record {
        Some(record) => {
            let recorded = record.device_instance_id.trim();
            let same_instance =
                !recorded.is_empty() && recorded.eq_ignore_ascii_case(devnode.instance_id.trim());
            same_instance
                && match &devnode.tag {
                    TagRead::Read(tag) => {
                        let id = record.record_id.trim();
                        !id.is_empty()
                            && tag
                                .record_id
                                .as_deref()
                                .is_some_and(|tagged| guid_eq(tagged, id))
                    }
                    TagRead::Absent | TagRead::Unreadable => {
                        devnode.hardware_ids.first().map(String::as_str) == Some(HARDWARE_ID)
                            && same_time(
                                devnode.first_install_date,
                                record.device_first_install_date,
                            )
                    }
                }
        }
        None => match &devnode.tag {
            TagRead::Read(tag) => {
                tag.created_by_crossfx
                    && same_time(tag.first_install_date, devnode.first_install_date)
            }
            TagRead::Absent | TagRead::Unreadable => false,
        },
    };
    if owned {
        Ownership::CrossFx
    } else {
        Ownership::Other
    }
}

/// Two GUID strings name the same GUID: braces and case aside.
fn guid_eq(a: &str, b: &str) -> bool {
    let bare = |s: &str| {
        s.trim()
            .trim_start_matches('{')
            .trim_end_matches('}')
            .to_ascii_lowercase()
    };
    bare(a) == bare(b)
}

/// Two times agree only when both are known and equal.
fn same_time(a: Option<u64>, b: Option<u64>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a == b)
}

// ---- driver versions ------------------------------------------------------------------------

/// A driver version, `14.1.0.0`, as `DriverVer` and `DEVPKEY_Device_DriverVersion` give it;
/// ordered part by part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DriverVersion(pub [u16; 4]);

impl DriverVersion {
    /// `text` as a version: one to four dot-separated numbers, missing ones 0. `None` for
    /// anything else.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = [0u16; 4];
        for (count, part) in text.trim().split('.').enumerate() {
            *parts.get_mut(count)? = part.trim().parse().ok()?;
        }
        Some(Self(parts))
    }

    /// How this version compares with the bundled one for `arch`, if one is bundled.
    #[must_use]
    pub fn cmp_bundled(self, arch: &str) -> Option<Ordering> {
        bundled_for(arch).map(|b| self.cmp(&b.version))
    }
}

impl fmt::Display for DriverVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d] = self.0;
        write!(f, "{a}.{b}.{c}.{d}")
    }
}

// ---- the record's values --------------------------------------------------------------------

/// One registry value as the caller read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegValue {
    /// `REG_DWORD`.
    Dword(u32),
    /// `REG_QWORD`.
    Qword(u64),
    /// `REG_SZ`.
    Sz(String),
    /// `REG_MULTI_SZ`.
    MultiSz(Vec<String>),
}

impl RegValue {
    fn text(&self) -> Option<&str> {
        match self {
            Self::Sz(text) => Some(text.as_str()),
            _ => None,
        }
    }

    fn list(&self) -> Option<&[String]> {
        match self {
            Self::MultiSz(list) => Some(list),
            _ => None,
        }
    }

    fn number(&self) -> Option<u64> {
        match self {
            Self::Dword(n) => Some(u64::from(*n)),
            Self::Qword(n) => Some(*n),
            _ => None,
        }
    }
}

/// The record's `State`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordState {
    /// A first install is under way.
    Installing,
    /// An update is under way.
    Updating,
    /// Done.
    Installed,
    /// Done, and the device needs a restart (the helper's exit 30).
    RebootPending,
    /// A value this CrossFX does not know (a later one's), kept as read.
    Other(String),
}

impl RecordState {
    /// The value as written.
    #[must_use]
    pub fn key(&self) -> &str {
        match self {
            Self::Installing => "Installing",
            Self::Updating => "Updating",
            Self::Installed => "Installed",
            Self::RebootPending => "RebootPending",
            Self::Other(text) => text,
        }
    }

    /// The state a written value stands for.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        match text.trim() {
            "Installing" => Self::Installing,
            "Updating" => Self::Updating,
            "Installed" => Self::Installed,
            "RebootPending" => Self::RebootPending,
            other => Self::Other(other.to_owned()),
        }
    }
}

/// The record's `DefaultsRestore` (driver design §3.2 item 9, §4.5 rule 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultsRestore {
    /// A role is left for the engine's start-time one-shot.
    Pending,
    /// The helper put every role back.
    Done,
}

impl DefaultsRestore {
    /// The value as written.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Done => "done",
        }
    }

    /// The value a written one stands for; `None` for anything else.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            t if t.eq_ignore_ascii_case("pending") => Some(Self::Pending),
            t if t.eq_ignore_ascii_case("done") => Some(Self::Done),
            _ => None,
        }
    }
}

/// One of the three default render roles Windows keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// `eConsole`.
    Console,
    /// `eMultimedia`.
    Multimedia,
    /// `eCommunications`.
    Communications,
}

impl Role {
    /// All three, in the record's order.
    pub const ALL: [Self; 3] = [Self::Console, Self::Multimedia, Self::Communications];

    /// The name in the record and in logs.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Console => "console",
            Self::Multimedia => "multimedia",
            Self::Communications => "communications",
        }
    }

    /// The role a written [`Role::key`] names, any case; `None` for anything else.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|role| role.key().eq_ignore_ascii_case(text.trim()))
    }
}

/// The record's `DefaultsBefore`: each role's default render endpoint before the install, `None`
/// for a role with no default (or recorded as none). Written `console=<id>`, `multimedia=<id>`,
/// `communications=<id>`; an empty id is none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DefaultsBefore {
    /// `console=`.
    pub console: Option<String>,
    /// `multimedia=`.
    pub multimedia: Option<String>,
    /// `communications=`.
    pub communications: Option<String>,
}

impl DefaultsBefore {
    /// The endpoint id recorded for `role`.
    #[must_use]
    pub fn get(&self, role: Role) -> Option<&str> {
        match role {
            Role::Console => self.console.as_deref(),
            Role::Multimedia => self.multimedia.as_deref(),
            Role::Communications => self.communications.as_deref(),
        }
    }

    /// Records `id` for `role`.
    pub fn set(&mut self, role: Role, id: Option<String>) {
        let id = id.filter(|id| !id.trim().is_empty());
        match role {
            Role::Console => self.console = id,
            Role::Multimedia => self.multimedia = id,
            Role::Communications => self.communications = id,
        }
    }

    /// Whether every role is none.
    #[must_use]
    pub fn is_none(&self) -> bool {
        Role::ALL.iter().all(|&role| self.get(role).is_none())
    }

    /// The MULTI_SZ lines, one per role, in [`Role::ALL`]'s order.
    #[must_use]
    pub fn to_lines(&self) -> Vec<String> {
        Role::ALL
            .iter()
            .map(|&role| format!("{}={}", role.key(), self.get(role).unwrap_or("")))
            .collect()
    }

    /// The lines read back; an unknown line is ignored.
    #[must_use]
    pub fn from_lines(lines: &[String]) -> Self {
        let mut defaults = Self::default();
        for line in lines {
            if let Some((name, id)) = line.split_once('=')
                && let Some(&role) = Role::ALL
                    .iter()
                    .find(|role| role.key().eq_ignore_ascii_case(name.trim()))
            {
                defaults.set(role, Some(id.trim().to_owned()));
            }
        }
        defaults
    }
}

/// One `Packages` entry: `<oemNN.inf>;<INF SHA-256>;added=<0 or 1>;<version>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageEntry {
    /// The published name in the driver store, `oem12.inf`.
    pub published_name: String,
    /// The SHA-256 of its INF, lower-case hex.
    pub inf_sha256: String,
    /// Whether this CrossFX's run added it (else it found it staged).
    pub added: bool,
    /// Its `DriverVer` version.
    pub version: String,
}

impl PackageEntry {
    /// An entry read back; `None` when it is not in the written form.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split(';');
        let published_name = parts.next()?.trim();
        let inf_sha256 = parts.next()?.trim();
        let added = match parts.next()?.trim() {
            "added=1" => true,
            "added=0" => false,
            _ => return None,
        };
        let version = parts.next()?.trim();
        if parts.next().is_some() || published_name.is_empty() {
            return None;
        }
        Some(Self {
            published_name: published_name.to_owned(),
            inf_sha256: inf_sha256.to_ascii_lowercase(),
            added,
            version: version.to_owned(),
        })
    }
}

impl fmt::Display for PackageEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{};{};added={};{}",
            self.published_name,
            self.inf_sha256,
            u8::from(self.added),
            self.version
        )
    }
}

/// The record, as far as the app and the engine read it. Lenient: a value of the wrong type or in
/// a form this CrossFX does not know is left out, and only a missing or zero `RecordVersion`, or no
/// `RecordId`, makes it no record at all.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record {
    /// `RecordVersion`, ≥ 1.
    pub version: u32,
    /// `RecordId`, `DeviceInstanceId` and `DeviceFirstInstallDate`.
    pub keys: RecordKeys,
    /// `State`.
    pub state: Option<RecordState>,
    /// `HardwareId`.
    pub hardware_id: Option<String>,
    /// `Packages`, the entries in the written form.
    pub packages: Vec<PackageEntry>,
    /// `InstalledVersion`.
    pub installed_version: Option<DriverVersion>,
    /// `InstalledDate`, the bound driver's `DriverVer` date as the helper wrote it (ISO 8601).
    pub installed_date: Option<DriverDate>,
    /// `DefaultsBefore`.
    pub defaults_before: DefaultsBefore,
    /// `DefaultsRestore`.
    pub defaults_restore: Option<DefaultsRestore>,
    /// `DefaultsUser`: a SID, `S-1-5-21-…`.
    pub defaults_user: Option<String>,
}

impl Record {
    /// The record from its values, `read(name)` giving each one the caller read; `None` when
    /// there is no record (module docs, "Whose devnode it is").
    pub fn from_values(read: impl Fn(&str) -> Option<RegValue>) -> Option<Self> {
        let version = read(value::RECORD_VERSION)?.number()?;
        let version = u32::try_from(version).ok().filter(|&v| v >= 1)?;
        let text = |name: &str| {
            read(name)
                .and_then(|v| v.text().map(|t| t.trim().to_owned()))
                .filter(|t| !t.is_empty())
        };
        let record_id = text(value::RECORD_ID)?;
        let keys = RecordKeys {
            record_id,
            device_instance_id: text(value::DEVICE_INSTANCE_ID).unwrap_or_default(),
            device_first_install_date: text(value::DEVICE_FIRST_INSTALL_DATE)
                .and_then(|t| iso_to_filetime(&t)),
        };
        let packages = read(value::PACKAGES)
            .and_then(|v| v.list().map(<[String]>::to_vec))
            .unwrap_or_default()
            .iter()
            .filter_map(|line| PackageEntry::parse(line))
            .collect();
        let defaults_before = read(value::DEFAULTS_BEFORE)
            .and_then(|v| v.list().map(DefaultsBefore::from_lines))
            .unwrap_or_default();
        Some(Self {
            version,
            keys,
            state: text(value::STATE).map(|t| RecordState::parse(&t)),
            hardware_id: text(value::HARDWARE_ID),
            packages,
            installed_version: text(value::INSTALLED_VERSION)
                .and_then(|t| DriverVersion::parse(&t)),
            installed_date: text(value::INSTALLED_DATE).and_then(|t| DriverDate::parse_iso(&t)),
            defaults_before,
            defaults_restore: text(value::DEFAULTS_RESTORE)
                .and_then(|t| DefaultsRestore::parse(&t)),
            defaults_user: text(value::DEFAULTS_USER),
        })
    }
}

// ---- FILETIME as text -----------------------------------------------------------------------

/// 100 ns ticks from 1601-01-01 to 1970-01-01.
const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
/// 100 ns ticks per second.
const TICKS_PER_SECOND: u64 = 10_000_000;

/// A FILETIME (100 ns ticks since 1601-01-01 UTC) as the record writes it:
/// `YYYY-MM-DDTHH:MM:SS.fffffffZ`, exact to the tick. Times before 1970 are not written by
/// anything CrossFX reads and come out as 1970-01-01.
#[must_use]
pub fn filetime_to_iso(filetime: u64) -> String {
    let ticks = filetime.saturating_sub(UNIX_EPOCH_TICKS);
    let secs = ticks / TICKS_PER_SECOND;
    let fraction = ticks % TICKS_PER_SECOND;
    let days = secs / 86_400;
    let rest = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{fraction:07}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// The FILETIME [`filetime_to_iso`] wrote; `None` for any other text.
#[must_use]
pub fn iso_to_filetime(text: &str) -> Option<u64> {
    let text = text.trim();
    let bytes = text.as_bytes();
    if bytes.len() != 28
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
        || bytes[19] != b'.'
        || bytes[27] != b'Z'
    {
        return None;
    }
    let number = |from: usize, to: usize| -> Option<u64> {
        let part = text.get(from..to)?;
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse().ok())
            .flatten()
    };
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    let fraction = number(20, 27)?;
    if year < 1970
        || !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + hour * 3600 + minute * 60 + second;
    secs.checked_mul(TICKS_PER_SECOND)?
        .checked_add(fraction)?
        .checked_add(UNIX_EPOCH_TICKS)
}

const fn is_leap(year: u64) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

const fn days_in_month(year: u64, month: u64) -> u64 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a date on or after it (Howard Hinnant's `days_from_civil`).
const fn days_from_civil(year: u64, month: u64, day: u64) -> u64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date `days` after 1970-01-01 (Howard Hinnant's `civil_from_days`).
const fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

// The helper's side of the formats: the (date, version) order, the whole record, the tag.
mod helper;
pub use helper::{
    DevnodeStep, DriverDate, DriverVer, RECORD_VALUE_NAMES, RecordData, TagData, TagValue,
    found_devnode_line, found_package_line, kept_at_uninstall, kind_key, previous_line,
};

#[cfg(test)]
mod helper_tests;
#[cfg(test)]
mod tests;
