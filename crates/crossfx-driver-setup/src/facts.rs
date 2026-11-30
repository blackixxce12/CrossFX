//! What the helper reads before it decides (driver design rev 2 §3.2.2, rev 3 §3.2 items 1, 3 and
//! 6): the FxSound-installed check, the native machine, every FxSound or DFX devnode, the staged
//! packages, CrossFX's record and the platform. Plain data: the real `Os` (`crate::win`) reads it,
//! the tests write it out by hand. No memory-integrity fact: no row uses one (OD23, T-U4).

use crossfx_core::fxvad::{
    self, DriverKind, DriverVer, Ownership, RecordData, RecordKeys, TagData, TagRead,
};
use serde::Serialize;

/// The architecture this helper is built for: the record's `Arch` and the bundle it carries.
#[cfg(target_arch = "aarch64")]
pub const HELPER_ARCH: &str = "arm64";
/// The architecture this helper is built for: the record's `Arch` and the bundle it carries.
#[cfg(not(target_arch = "aarch64"))]
pub const HELPER_ARCH: &str = "x64";

/// The machine Windows runs natively.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Arch {
    /// `IMAGE_FILE_MACHINE_AMD64`.
    X64,
    /// `IMAGE_FILE_MACHINE_ARM64`.
    Arm64,
    /// Anything else, or a machine that could not be read.
    Other,
}

impl Arch {
    /// The record's spelling.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::X64 => "x64",
            Self::Arm64 => "arm64",
            Self::Other => "other",
        }
    }
}

/// Windows Installer's answer for FxSound's UpgradeCode (existence only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProductQuery {
    /// A product of the UpgradeCode is registered.
    Installed,
    /// None is.
    NotInstalled,
    /// The query failed, with its Windows error: counts as installed (fail closed).
    Failed(u32),
    /// A product of the UpgradeCode is registered only per user — which an unprivileged program
    /// can do, while FxSound's own installer is per-machine: counted as not installed, and
    /// reported as a fact (pb4).
    PerUserOnly,
}

/// One product of FxSound's UpgradeCode, asked in the machine context
/// (`MsiGetProductInfoExW(…, MSIINSTALLCONTEXT_MACHINE, "State")`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MachineRegistration {
    /// Registered per machine.
    Registered,
    /// Not in the machine context (`ERROR_UNKNOWN_PRODUCT`): a per-user registration.
    NotPerMachine,
    /// The query failed with this Windows error.
    Failed(u32),
}

/// The product half of the FxSound check from the related products' machine-context answers:
/// only a per-machine registration counts as FxSound installed; an enumeration or query that
/// failed counts as installed (fail closed); per-user registrations alone do not count.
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

/// The FxSound-installed check (rev 3 §3.2 item 1, D5): its product half and its process half.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FxsoundCheck {
    /// `MsiEnumRelatedProducts` on [`fxvad::FXSOUND_UPGRADE_CODE`], each product asked in the
    /// machine context ([`product_query`]).
    pub product: ProductQuery,
    /// A process whose image name is `FxSound.exe`, in any case, from any folder.
    pub process: bool,
}

impl FxsoundCheck {
    /// The product half: registered per machine, or the query failed.
    #[must_use]
    pub const fn product_installed(&self) -> bool {
        !matches!(
            self.product,
            ProductQuery::NotInstalled | ProductQuery::PerUserOnly
        )
    }

    /// `plan` and `install` (row 1): either half means installed.
    #[must_use]
    pub const fn installed_for_install(&self) -> bool {
        self.product_installed() || self.process
    }

    /// `remove`, `forget` and `rollback`: which of rev 3's three cases.
    #[must_use]
    pub const fn for_remove(&self) -> RemoveFxsound {
        if self.product_installed() {
            RemoveFxsound::Installed
        } else if self.process {
            RemoveFxsound::ProcessOnly
        } else {
            RemoveFxsound::Absent
        }
    }
}

/// The FxSound check as `remove` reads it (T-U5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoveFxsound {
    /// The product half: R1, exit 3 — the record goes, the tagged devnode stays.
    Installed,
    /// Only the process half: exit 9 — nothing changes, the record and the devnode stay.
    ProcessOnly,
    /// Neither: R1b onwards.
    Absent,
}

/// The driver bound to a devnode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BoundDriver {
    /// `DEVPKEY_Device_DriverInfPath`: the published name, `oem42.inf`.
    pub inf_path: String,
    /// The INF's original name in the driver store (`fxvad.inf`), when it could be read.
    pub original_name: Option<String>,
    /// `DEVPKEY_Device_DriverProvider`.
    pub provider: Option<String>,
    /// `DEVPKEY_Device_DriverDate` and `DEVPKEY_Device_DriverVersion`.
    #[serde(serialize_with = "ser_ver")]
    pub ver: Option<DriverVer>,
}

impl BoundDriver {
    /// FxSound LLC's `fxvad.inf` by its original name and provider (E5's test of a new devnode).
    #[must_use]
    pub fn is_fxsound_fxvad(&self) -> bool {
        self.original_name
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case("fxvad.inf"))
            && self
                .provider
                .as_deref()
                .is_some_and(|provider| provider.trim().eq_ignore_ascii_case("FxSound"))
    }
}

fn ser_ver<S: serde::Serializer>(ver: &Option<DriverVer>, s: S) -> Result<S::Ok, S::Error> {
    match ver {
        Some(ver) => s.serialize_str(&ver.to_inf()),
        None => s.serialize_none(),
    }
}

/// CrossFX's tag on a devnode, as read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum TagState {
    /// Some or all of its properties.
    Read(TagData),
    /// The properties were readable and no tag is there.
    #[default]
    Absent,
    /// The tag could not be read.
    Unreadable,
}

/// One devnode of FxSound LLC's drivers, present or not, as the helper read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevnodeInfo {
    /// The device instance id.
    pub instance_id: String,
    /// Which driver ([`fxvad::classify`] on its service and ids).
    pub kind: DriverKind,
    /// `DEVPKEY_Device_Service`.
    pub service: Option<String>,
    /// `DEVPKEY_Device_HardwareIds`, in order and as written.
    pub hardware_ids: Vec<String>,
    /// Whether the devnode is present (`CM_Get_DevNode_Status` succeeds).
    pub present: bool,
    /// `DN_STARTED`.
    pub started: bool,
    /// Its problem code, when it has one.
    pub problem: Option<u32>,
    /// The bound driver, when one is.
    pub driver: Option<BoundDriver>,
    /// `DEVPKEY_Device_InstallDate`, a FILETIME.
    pub install_date: Option<u64>,
    /// `DEVPKEY_Device_FirstInstallDate`, a FILETIME.
    pub first_install_date: Option<u64>,
    /// CrossFX's tag.
    pub tag: TagState,
    /// A render endpoint of it is disabled in Sound settings and none is active.
    pub endpoint_disabled: bool,
    /// A render endpoint in any state has this devnode as its parent.
    pub render_endpoint: bool,
}

impl DevnodeInfo {
    /// What [`fxvad::ownership`] decides on.
    #[must_use]
    pub fn ownership_devnode(&self) -> fxvad::Devnode {
        fxvad::Devnode {
            instance_id: self.instance_id.clone(),
            hardware_ids: self.hardware_ids.clone(),
            first_install_date: self.first_install_date,
            tag: match &self.tag {
                TagState::Read(tag) => TagRead::Read(tag.ownership_tag()),
                TagState::Absent => TagRead::Absent,
                TagState::Unreadable => TagRead::Unreadable,
            },
        }
    }

    /// Whose it is, by the one ownership function, given the record's keys if there is one.
    #[must_use]
    pub fn ownership(&self, record: Option<&RecordKeys>) -> Ownership {
        fxvad::ownership(record, &self.ownership_devnode())
    }

    /// Present, started, without a problem code: the driver runs.
    #[must_use]
    pub const fn working(&self) -> bool {
        self.present && self.started && self.problem.is_none()
    }

    /// Disabled in Device Manager (problem 22) or its endpoint in Sound settings.
    #[must_use]
    pub fn disabled(&self) -> bool {
        self.problem == Some(PROBLEM_DISABLED) || (self.problem.is_none() && self.endpoint_disabled)
    }

    /// The bound driver's (date, version), when known.
    #[must_use]
    pub fn bound_ver(&self) -> Option<DriverVer> {
        self.driver.as_ref().and_then(|d| d.ver)
    }

    /// The tag's full data, when read.
    #[must_use]
    pub const fn tag_data(&self) -> Option<&TagData> {
        match &self.tag {
            TagState::Read(tag) => Some(tag),
            _ => None,
        }
    }
}

/// `CM_PROB_DISABLED`.
pub const PROBLEM_DISABLED: u32 = 22;

/// `CM_PROB_NEED_RESTART`: the device's install finishes at the next restart (an exit-30 install).
pub const PROBLEM_NEED_RESTART: u32 = 14;

/// A package in the driver store that matches `ROOT\FXVAD`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StagedPackage {
    /// Its published name, `oem12.inf`.
    pub published_name: String,
    /// Its original name, `fxvad.inf`, when known.
    pub original_name: Option<String>,
    /// Its provider.
    pub provider: Option<String>,
    /// Its `DriverVer`.
    #[serde(serialize_with = "ser_ver")]
    pub ver: Option<DriverVer>,
}

impl StagedPackage {
    /// FxSound LLC's `fxvad.inf` (the original name and the provider), which E1 may skip for.
    #[must_use]
    pub fn is_fxsound(&self) -> bool {
        self.original_name
            .as_deref()
            .is_none_or(|name| name.eq_ignore_ascii_case("fxvad.inf"))
            && self
                .provider
                .as_deref()
                .is_some_and(|provider| provider.trim().eq_ignore_ascii_case("FxSound"))
    }
}

/// The platform, for `plan`'s report; no row decides on it but the native machine.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Platform {
    /// A workstation (`ProductType = WinNT`), not a server; `None` when it could not be read.
    pub workstation: Option<bool>,
    /// `Audiosrv` and `AudioEndpointBuilder` both run.
    pub audio_services: Option<bool>,
    /// `UEFISecureBootEnabled`.
    pub secure_boot: Option<u32>,
    /// Smart App Control's `VerifiedAndReputablePolicyState`.
    pub smart_app_control: Option<u32>,
}

/// Everything `plan` and `install` decide on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// The FxSound-installed check.
    pub fxsound: FxsoundCheck,
    /// The native machine.
    pub native: Arch,
    /// Every devnode of FxSound LLC's drivers, present or not.
    pub devnodes: Vec<DevnodeInfo>,
    /// The packages in the driver store that match `ROOT\FXVAD`.
    pub staged: Vec<StagedPackage>,
    /// CrossFX's record.
    pub record: Option<RecordData>,
    /// The platform.
    pub platform: Platform,
}

impl Facts {
    /// The record's keys, for [`fxvad::ownership`].
    #[must_use]
    pub fn record_keys(&self) -> Option<RecordKeys> {
        self.record.as_ref().map(RecordData::keys)
    }

    /// The present fxvad devnodes (DFX devices do not count, rev 2 §3.2.3).
    pub fn present_fxvad(&self) -> impl Iterator<Item = &DevnodeInfo> {
        self.devnodes
            .iter()
            .filter(|d| d.present && d.kind == DriverKind::Fxvad)
    }

    /// The present fxvad devnode CrossFX owns, by the one ownership function.
    #[must_use]
    pub fn owned(&self) -> Option<&DevnodeInfo> {
        let keys = self.record_keys();
        self.present_fxvad()
            .find(|d| d.ownership(keys.as_ref()) == Ownership::CrossFx)
    }

    /// The bundled (date, version) for this helper's architecture.
    #[must_use]
    pub fn bundled() -> Option<DriverVer> {
        DriverVer::bundled(HELPER_ARCH)
    }

    /// The best staged FxSound package, by the PnP order.
    #[must_use]
    pub fn best_staged(&self) -> Option<&StagedPackage> {
        self.staged
            .iter()
            .filter(|p| p.is_fxsound() && p.ver.is_some())
            .max_by_key(|p| p.ver)
    }

    /// The (date, version) that will bind on a new devnode: the best of the bundle and the staged
    /// FxSound packages (rev 2 §3.2.2).
    #[must_use]
    pub fn version_that_binds(&self) -> Option<DriverVer> {
        let staged = self.best_staged().and_then(|p| p.ver);
        match (Self::bundled(), staged) {
            (Some(bundle), Some(staged)) => Some(bundle.max(staged)),
            (bundle, staged) => bundle.or(staged),
        }
    }

    /// Whether E1 is skipped: a staged FxSound package at least as new as the bundle.
    #[must_use]
    pub fn stage_skipped(&self) -> bool {
        match (Self::bundled(), self.best_staged().and_then(|p| p.ver)) {
            (Some(bundle), Some(staged)) => staged >= bundle,
            _ => false,
        }
    }
}
