//! What the elevated helper `crossfx-driver-setup.exe` writes and compares, in the one place of
//! the record's formats (driver design rev 3 §3.2, §3.3; rev 2 §3.2.3, §3.3): the driver's
//! (date, version) order, the whole record as the helper writes it ([`RecordData`], T-U18's write
//! half beside [`super::Record`]'s lenient read), the self-describing tag ([`TagData`]) and the
//! `FoundBefore` lines.
//!
//! Pure, like the rest of [`super`]: the helper reads and writes the machine, these are the
//! values it reads and writes.

use std::cmp::Ordering;
use std::fmt;

use super::{
    DefaultsBefore, DefaultsRestore, DriverKind, DriverVersion, PackageEntry, RECORD_VERSION,
    RecordKeys, RecordState, RegValue, Role, Tag, civil_from_days, days_from_civil, days_in_month,
    filetime_to_iso, iso_to_filetime, value,
};

// ---- the driver's (date, version) -----------------------------------------------------------

/// A driver's date: `DriverVer`'s `MM/DD/YYYY`, `DEVPKEY_Device_DriverDate`'s FILETIME, or the
/// record's ISO `YYYY-MM-DD`. Ordered by year, month, day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DriverDate {
    /// The year, ≥ 1970.
    pub year: u16,
    /// 1–12.
    pub month: u8,
    /// 1–31.
    pub day: u8,
}

impl DriverDate {
    /// A date that exists (1970 or later); `None` otherwise.
    #[must_use]
    pub fn new(year: u16, month: u8, day: u8) -> Option<Self> {
        let valid = year >= 1970
            && (1..=12).contains(&month)
            && day >= 1
            && u64::from(day) <= days_in_month(u64::from(year), u64::from(month));
        valid.then_some(Self { year, month, day })
    }

    /// `DriverVer`'s date, `MM/DD/YYYY` (one or two digits for month and day, as the INF
    /// syntax allows).
    #[must_use]
    pub fn parse_inf(text: &str) -> Option<Self> {
        let mut parts = text.trim().split('/');
        let month = parts.next()?.trim().parse().ok()?;
        let day = parts.next()?.trim().parse().ok()?;
        let year = parts.next()?.trim().parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Self::new(year, month, day)
    }

    /// The record's form, `YYYY-MM-DD`.
    #[must_use]
    pub fn parse_iso(text: &str) -> Option<Self> {
        let text = text.trim();
        let bytes = text.as_bytes();
        if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
            return None;
        }
        if !text
            .bytes()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
        {
            return None;
        }
        let year = text.get(0..4)?.parse().ok()?;
        let month = text.get(5..7)?.parse().ok()?;
        let day = text.get(8..10)?.parse().ok()?;
        Self::new(year, month, day)
    }

    /// The UTC day of a FILETIME, as `DEVPKEY_Device_DriverDate` holds it (midnight UTC of the
    /// INF's date). `None` before 1970.
    #[must_use]
    pub fn from_filetime(filetime: u64) -> Option<Self> {
        let ticks = filetime.checked_sub(super::UNIX_EPOCH_TICKS)?;
        let days = ticks / super::TICKS_PER_SECOND / 86_400;
        let (year, month, day) = civil_from_days(days);
        Self::new(
            u16::try_from(year).ok()?,
            u8::try_from(month).ok()?,
            u8::try_from(day).ok()?,
        )
    }

    /// Midnight UTC of the date as a FILETIME.
    #[must_use]
    pub fn to_filetime(self) -> u64 {
        let days = days_from_civil(
            u64::from(self.year),
            u64::from(self.month),
            u64::from(self.day),
        );
        days * 86_400 * super::TICKS_PER_SECOND + super::UNIX_EPOCH_TICKS
    }
}

impl fmt::Display for DriverDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

/// A driver package's (date, version), ordered the way PnP ranks packages of equal signature
/// score: the later date wins, then the higher version (rev 2 §3.2.3) — so a package with a later
/// date and a lower version outranks the other (the ARM64 case of T-U2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DriverVer {
    /// `DriverVer`'s date; compared first.
    pub date: DriverDate,
    /// `DriverVer`'s version; compared second.
    pub version: DriverVersion,
}

impl DriverVer {
    /// The INF's `DriverVer` value, `MM/DD/YYYY,a.b.c.d` (spaces around either part allowed).
    #[must_use]
    pub fn parse_inf(text: &str) -> Option<Self> {
        let (date, version) = text.split_once(',')?;
        Some(Self {
            date: DriverDate::parse_inf(date)?,
            version: DriverVersion::parse(version)?,
        })
    }

    /// The bundled driver for `arch`, from [`super::BUNDLED`].
    #[must_use]
    pub fn bundled(arch: &str) -> Option<Self> {
        let bundled = super::bundled_for(arch)?;
        Some(Self {
            date: DriverDate::parse_iso(bundled.date)?,
            version: bundled.version,
        })
    }

    /// How this one ranks against `other` (the PnP order of the type docs).
    #[must_use]
    pub fn rank(&self, other: &Self) -> Ordering {
        self.cmp(other)
    }

    /// The INF's form, `MM/DD/YYYY,a.b.c.d`.
    #[must_use]
    pub fn to_inf(&self) -> String {
        format!(
            "{:02}/{:02}/{:04},{}",
            self.date.month, self.date.day, self.date.year, self.version
        )
    }
}

impl fmt::Display for DriverVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.version, self.date)
    }
}

// ---- the whole record, as the helper writes it ------------------------------------------------

/// The record's `DevnodeStep` (row 11 only): how far the creation of CrossFX's devnode came, so
/// that a recovery undoes exactly that.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DevnodeStep {
    /// `SetupDiCreateDeviceInfo` gave the instance id; the devnode is not registered yet.
    Created,
    /// `DIF_REGISTERDEVICE` registered it.
    Registered,
    /// CrossFX's tag is on it.
    Tagged,
    /// `DiInstallDevice` installed the driver on it.
    Installed,
}

impl DevnodeStep {
    /// The value as written.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Created => "Created",
            Self::Registered => "Registered",
            Self::Tagged => "Tagged",
            Self::Installed => "Installed",
        }
    }

    /// The step a written value stands for; `None` for anything else.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "Created" => Some(Self::Created),
            "Registered" => Some(Self::Registered),
            "Tagged" => Some(Self::Tagged),
            "Installed" => Some(Self::Installed),
            _ => None,
        }
    }
}

/// The whole record `HKLM\SOFTWARE\CrossFX\Fxvad` as the helper writes and reads it (rev 2 §3.3,
/// rev 3 §3.2 item 9). Every value but `RecordVersion` and `RecordId` is optional: the record is
/// written step by step (write-ahead), and a later CrossFX's record may lack a value or carry
/// more. Unknown values are left where they are: the helper only writes the names it knows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecordData {
    /// `RecordVersion` as read; the helper writes `max(read, RECORD_VERSION)`, never lower.
    pub version: u32,
    /// `RecordId`: a GUID, `{…}`.
    pub record_id: String,
    /// `State`.
    pub state: Option<RecordState>,
    /// `DevnodeStep`.
    pub devnode_step: Option<DevnodeStep>,
    /// `DeviceInstanceId`.
    pub device_instance_id: Option<String>,
    /// `HardwareId`.
    pub hardware_id: Option<String>,
    /// `Packages`.
    pub packages: Vec<PackageEntry>,
    /// `Previous`: `InfPath;version;date` of the driver bound before an update or repair.
    pub previous: Option<String>,
    /// `BundledVersion`.
    pub bundled_version: Option<String>,
    /// `BundledDate`.
    pub bundled_date: Option<String>,
    /// `Arch`.
    pub arch: Option<String>,
    /// `InstalledVersion`.
    pub installed_version: Option<String>,
    /// `InstalledDate`.
    pub installed_date: Option<String>,
    /// `DeviceInstallDate`, a FILETIME written with [`filetime_to_iso`].
    pub device_install_date: Option<u64>,
    /// `DeviceDriverInfPath`.
    pub device_driver_inf_path: Option<String>,
    /// `DeviceFirstInstallDate`, a FILETIME written with [`filetime_to_iso`].
    pub device_first_install_date: Option<u64>,
    /// `FoundBefore`: [`found_devnode_line`] and [`found_package_line`] lines.
    pub found_before: Vec<String>,
    /// `SourceTag`.
    pub source_tag: Option<String>,
    /// `SourceCommit`.
    pub source_commit: Option<String>,
    /// `DefaultsBefore`; `None` when not written.
    pub defaults_before: Option<DefaultsBefore>,
    /// `DefaultsRestore`.
    pub defaults_restore: Option<DefaultsRestore>,
    /// `DefaultsUser`: a SID; `None` where no user account can be named.
    pub defaults_user: Option<String>,
    /// `DefaultsMoved`: the roles the first installation found on the new endpoint after its
    /// settle window; `None` when not written (no first installation, or it has not got there).
    pub defaults_moved: Option<Vec<Role>>,
    /// `DefaultsRestored`: of those, the roles put back and read back on their old device.
    pub defaults_restored: Option<Vec<Role>>,
    /// `InstalledBy`: `CrossFX <version>`.
    pub installed_by: Option<String>,
    /// `InstalledAt`: ISO 8601 UTC, as [`filetime_to_iso`] writes it.
    pub installed_at: Option<String>,
}

/// Every value name the helper writes, in the order it lists them: what it deletes with the
/// record.
pub const RECORD_VALUE_NAMES: [&str; 26] = [
    value::RECORD_VERSION,
    value::RECORD_ID,
    value::STATE,
    value::DEVNODE_STEP,
    value::DEVICE_INSTANCE_ID,
    value::HARDWARE_ID,
    value::PACKAGES,
    value::PREVIOUS,
    value::BUNDLED_VERSION,
    value::BUNDLED_DATE,
    value::ARCH,
    value::INSTALLED_VERSION,
    value::INSTALLED_DATE,
    value::DEVICE_INSTALL_DATE,
    value::DEVICE_DRIVER_INF_PATH,
    value::DEVICE_FIRST_INSTALL_DATE,
    value::FOUND_BEFORE,
    value::SOURCE_TAG,
    value::SOURCE_COMMIT,
    value::DEFAULTS_BEFORE,
    value::DEFAULTS_RESTORE,
    value::DEFAULTS_USER,
    value::DEFAULTS_MOVED,
    value::DEFAULTS_RESTORED,
    value::INSTALLED_BY,
    value::INSTALLED_AT,
];

impl RecordData {
    /// A fresh record for a run that creates a devnode: version, id, the bundle and the source.
    #[must_use]
    pub fn new(record_id: &str, arch: &str) -> Self {
        let bundled = super::bundled_for(arch);
        Self {
            version: RECORD_VERSION,
            record_id: record_id.to_owned(),
            hardware_id: Some(super::HARDWARE_ID.to_owned()),
            bundled_version: bundled.map(|b| b.version.to_string()),
            bundled_date: bundled.map(|b| b.date.to_owned()),
            arch: Some(arch.to_owned()),
            source_tag: Some(super::SOURCE_TAG.to_owned()),
            source_commit: Some(super::SOURCE_COMMIT.to_owned()),
            ..Self::default()
        }
    }

    /// What [`super::ownership`] needs of it.
    #[must_use]
    pub fn keys(&self) -> RecordKeys {
        RecordKeys {
            record_id: self.record_id.clone(),
            device_instance_id: self.device_instance_id.clone().unwrap_or_default(),
            device_first_install_date: self.device_first_install_date,
        }
    }

    /// The values to write, `RecordVersion` never lower than `existing` (the version already in
    /// the key, if any). Absent fields are not listed: the record is written step by step, and a
    /// value the helper means to clear it deletes by name.
    #[must_use]
    pub fn to_values(&self, existing: Option<u32>) -> Vec<(&'static str, RegValue)> {
        let version = existing
            .map_or(RECORD_VERSION, |existing| existing.max(RECORD_VERSION))
            .max(self.version);
        let mut values = vec![
            (value::RECORD_VERSION, RegValue::Dword(version)),
            (value::RECORD_ID, RegValue::Sz(self.record_id.clone())),
        ];
        let mut text = |name: &'static str, text: Option<&str>| {
            if let Some(text) = text {
                values.push((name, RegValue::Sz(text.to_owned())));
            }
        };
        text(value::STATE, self.state.as_ref().map(RecordState::key));
        text(value::DEVNODE_STEP, self.devnode_step.map(DevnodeStep::key));
        text(
            value::DEVICE_INSTANCE_ID,
            self.device_instance_id.as_deref(),
        );
        text(value::HARDWARE_ID, self.hardware_id.as_deref());
        text(value::PREVIOUS, self.previous.as_deref());
        text(value::BUNDLED_VERSION, self.bundled_version.as_deref());
        text(value::BUNDLED_DATE, self.bundled_date.as_deref());
        text(value::ARCH, self.arch.as_deref());
        text(value::INSTALLED_VERSION, self.installed_version.as_deref());
        text(value::INSTALLED_DATE, self.installed_date.as_deref());
        let install = self.device_install_date.map(filetime_to_iso);
        text(value::DEVICE_INSTALL_DATE, install.as_deref());
        text(
            value::DEVICE_DRIVER_INF_PATH,
            self.device_driver_inf_path.as_deref(),
        );
        let first = self.device_first_install_date.map(filetime_to_iso);
        text(value::DEVICE_FIRST_INSTALL_DATE, first.as_deref());
        text(value::SOURCE_TAG, self.source_tag.as_deref());
        text(value::SOURCE_COMMIT, self.source_commit.as_deref());
        text(
            value::DEFAULTS_RESTORE,
            self.defaults_restore.map(DefaultsRestore::key),
        );
        text(value::DEFAULTS_USER, self.defaults_user.as_deref());
        text(value::INSTALLED_BY, self.installed_by.as_deref());
        text(value::INSTALLED_AT, self.installed_at.as_deref());
        values.push((
            value::PACKAGES,
            RegValue::MultiSz(self.packages.iter().map(ToString::to_string).collect()),
        ));
        values.push((
            value::FOUND_BEFORE,
            RegValue::MultiSz(self.found_before.clone()),
        ));
        if let Some(defaults) = &self.defaults_before {
            values.push((
                value::DEFAULTS_BEFORE,
                RegValue::MultiSz(defaults.to_lines()),
            ));
        }
        let roles =
            |roles: &[Role]| RegValue::MultiSz(roles.iter().map(|r| r.key().to_owned()).collect());
        if let Some(moved) = &self.defaults_moved {
            values.push((value::DEFAULTS_MOVED, roles(moved)));
        }
        if let Some(restored) = &self.defaults_restored {
            values.push((value::DEFAULTS_RESTORED, roles(restored)));
        }
        values
    }

    /// The record from its values, `read(name)` giving each one the caller read; `None` when
    /// there is no record (no `RecordVersion` ≥ 1, or no `RecordId`). Lenient: a value of the
    /// wrong type or form is left out; a higher `RecordVersion` (a later CrossFX's) is kept as
    /// read, so that writing it back never lowers it.
    pub fn from_values(read: impl Fn(&str) -> Option<RegValue>) -> Option<Self> {
        let version = match read(value::RECORD_VERSION)? {
            RegValue::Dword(n) => n,
            RegValue::Qword(n) => u32::try_from(n).unwrap_or(u32::MAX),
            _ => return None,
        };
        if version == 0 {
            return None;
        }
        let text = |name: &str| match read(name) {
            Some(RegValue::Sz(text)) => Some(text.trim().to_owned()).filter(|t| !t.is_empty()),
            _ => None,
        };
        let list = |name: &str| match read(name) {
            Some(RegValue::MultiSz(list)) => Some(list),
            _ => None,
        };
        Some(Self {
            version,
            record_id: text(value::RECORD_ID)?,
            state: text(value::STATE).map(|t| RecordState::parse(&t)),
            devnode_step: text(value::DEVNODE_STEP).and_then(|t| DevnodeStep::parse(&t)),
            device_instance_id: text(value::DEVICE_INSTANCE_ID),
            hardware_id: text(value::HARDWARE_ID),
            packages: list(value::PACKAGES)
                .unwrap_or_default()
                .iter()
                .filter_map(|line| PackageEntry::parse(line))
                .collect(),
            previous: text(value::PREVIOUS),
            bundled_version: text(value::BUNDLED_VERSION),
            bundled_date: text(value::BUNDLED_DATE),
            arch: text(value::ARCH),
            installed_version: text(value::INSTALLED_VERSION),
            installed_date: text(value::INSTALLED_DATE),
            device_install_date: text(value::DEVICE_INSTALL_DATE).and_then(|t| iso_to_filetime(&t)),
            device_driver_inf_path: text(value::DEVICE_DRIVER_INF_PATH),
            device_first_install_date: text(value::DEVICE_FIRST_INSTALL_DATE)
                .and_then(|t| iso_to_filetime(&t)),
            found_before: list(value::FOUND_BEFORE).unwrap_or_default(),
            source_tag: text(value::SOURCE_TAG),
            source_commit: text(value::SOURCE_COMMIT),
            defaults_before: list(value::DEFAULTS_BEFORE)
                .map(|lines| DefaultsBefore::from_lines(&lines)),
            defaults_restore: text(value::DEFAULTS_RESTORE)
                .and_then(|t| DefaultsRestore::parse(&t)),
            defaults_user: text(value::DEFAULTS_USER),
            defaults_moved: list(value::DEFAULTS_MOVED).map(|lines| roles_from_lines(&lines)),
            defaults_restored: list(value::DEFAULTS_RESTORED).map(|lines| roles_from_lines(&lines)),
            installed_by: text(value::INSTALLED_BY),
            installed_at: text(value::INSTALLED_AT),
        })
    }
}

/// The roles a `DefaultsMoved` or `DefaultsRestored` list names, in [`Role::ALL`]'s order, each
/// once; an unknown line is ignored.
fn roles_from_lines(lines: &[String]) -> Vec<Role> {
    Role::ALL
        .into_iter()
        .filter(|role| lines.iter().any(|line| Role::parse(line) == Some(*role)))
        .collect()
}

/// A `FoundBefore` line for a devnode `plan` saw: `instance;service;version;date`, an unknown
/// part empty.
#[must_use]
pub fn found_devnode_line(
    instance: &str,
    service: Option<&str>,
    driver: Option<&DriverVer>,
) -> String {
    format!(
        "{instance};{};{};{}",
        service.unwrap_or(""),
        driver.map(|d| d.version.to_string()).unwrap_or_default(),
        driver.map(|d| d.date.to_string()).unwrap_or_default()
    )
}

/// A `FoundBefore` line for a staged package `plan` saw: `oem;version;date`.
#[must_use]
pub fn found_package_line(published_name: &str, driver: &DriverVer) -> String {
    format!("{published_name};{};{}", driver.version, driver.date)
}

/// The record's `Previous`: `InfPath;version;date` of the driver bound before an update or a
/// repair.
#[must_use]
pub fn previous_line(inf_path: &str, driver: Option<&DriverVer>) -> String {
    format!(
        "{inf_path};{};{}",
        driver.map(|d| d.version.to_string()).unwrap_or_default(),
        driver.map(|d| d.date.to_string()).unwrap_or_default()
    )
}

// ---- the tag --------------------------------------------------------------------------------

/// One property of CrossFX's tag, in the type the configuration manager stores it as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagValue {
    /// `DEVPROP_TYPE_STRING`.
    Text(String),
    /// `DEVPROP_TYPE_STRING_LIST`.
    List(Vec<String>),
    /// `DEVPROP_TYPE_FILETIME`.
    FileTime(u64),
    /// `DEVPROP_TYPE_UINT32`.
    U32(u32),
}

/// CrossFX's self-describing tag on the devnode its helper created (rev 2 §3.3; the property ids
/// [`super::tag_pid`] in [`super::TAG_CATEGORY`]). E3 writes pids 2–8, E6 adds pid 9 (the same
/// FILETIME the record's `DeviceFirstInstallDate` holds) and refreshes pid 5; `forget` writes
/// pid 10.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagData {
    /// pid 2: the record's `RecordId`.
    pub record_id: Option<String>,
    /// pid 3: `CrossFX <version>` that created the devnode.
    pub created_by: Option<String>,
    /// pid 4: the install time, a FILETIME.
    pub install_time: Option<u64>,
    /// pid 5: `Packages`, in the record's form.
    pub packages: Vec<PackageEntry>,
    /// pid 6: the bundled INF's SHA-256 (of the placed CRLF bytes).
    pub inf_sha256: Option<String>,
    /// pid 7: `Arch`.
    pub arch: Option<String>,
    /// pid 8 = 1: created by CrossFX.
    pub created_by_crossfx: bool,
    /// pid 9: the devnode's `FirstInstallDate`, a FILETIME.
    pub first_install_date: Option<u64>,
    /// pid 10: "kept at uninstall" and the time.
    pub kept_at_uninstall: Option<String>,
}

/// The text `forget` writes in pid 10: `kept at uninstall <ISO time>`.
#[must_use]
pub fn kept_at_uninstall(filetime: u64) -> String {
    format!("kept at uninstall {}", filetime_to_iso(filetime))
}

impl TagData {
    /// The properties E3 writes on the devnode it has just created (pids 2–8).
    #[must_use]
    pub fn created(
        record_id: &str,
        created_by: &str,
        install_time: u64,
        inf_sha256: &str,
        arch: &str,
    ) -> Self {
        Self {
            record_id: Some(record_id.to_owned()),
            created_by: Some(created_by.to_owned()),
            install_time: Some(install_time),
            packages: Vec::new(),
            inf_sha256: Some(inf_sha256.to_owned()),
            arch: Some(arch.to_owned()),
            created_by_crossfx: true,
            first_install_date: None,
            kept_at_uninstall: None,
        }
    }

    /// The properties to write, `(pid, value)`, the ones set only.
    #[must_use]
    pub fn to_properties(&self) -> Vec<(u32, TagValue)> {
        use super::tag_pid;
        let mut out = Vec::new();
        if let Some(id) = &self.record_id {
            out.push((tag_pid::RECORD_ID, TagValue::Text(id.clone())));
        }
        if let Some(by) = &self.created_by {
            out.push((tag_pid::CREATED_BY, TagValue::Text(by.clone())));
        }
        if let Some(time) = self.install_time {
            out.push((tag_pid::INSTALL_TIME, TagValue::FileTime(time)));
        }
        out.push((
            tag_pid::PACKAGES,
            TagValue::List(self.packages.iter().map(ToString::to_string).collect()),
        ));
        if let Some(hash) = &self.inf_sha256 {
            out.push((tag_pid::INF_SHA256, TagValue::Text(hash.clone())));
        }
        if let Some(arch) = &self.arch {
            out.push((tag_pid::ARCH, TagValue::Text(arch.clone())));
        }
        if self.created_by_crossfx {
            out.push((tag_pid::CREATED_BY_CROSSFX, TagValue::U32(1)));
        }
        if let Some(first) = self.first_install_date {
            out.push((tag_pid::FIRST_INSTALL_DATE, TagValue::FileTime(first)));
        }
        if let Some(kept) = &self.kept_at_uninstall {
            out.push((tag_pid::KEPT_AT_UNINSTALL, TagValue::Text(kept.clone())));
        }
        out
    }

    /// The tag from its properties, `read(pid)` giving each one the caller read; `None` when no
    /// property of the tag is there. A property of the wrong type is left out.
    pub fn from_properties(read: impl Fn(u32) -> Option<TagValue>) -> Option<Self> {
        use super::tag_pid;
        let text = |pid| match read(pid) {
            Some(TagValue::Text(text)) => Some(text.trim().to_owned()).filter(|t| !t.is_empty()),
            _ => None,
        };
        let time = |pid| match read(pid) {
            Some(TagValue::FileTime(time)) => Some(time),
            _ => None,
        };
        let packages = match read(tag_pid::PACKAGES) {
            Some(TagValue::List(list)) => Some(
                list.iter()
                    .filter_map(|line| PackageEntry::parse(line))
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        };
        let created = matches!(read(tag_pid::CREATED_BY_CROSSFX), Some(TagValue::U32(1)));
        let tag = Self {
            record_id: text(tag_pid::RECORD_ID),
            created_by: text(tag_pid::CREATED_BY),
            install_time: time(tag_pid::INSTALL_TIME),
            packages: packages.clone().unwrap_or_default(),
            inf_sha256: text(tag_pid::INF_SHA256).map(|t| t.to_ascii_lowercase()),
            arch: text(tag_pid::ARCH),
            created_by_crossfx: created,
            first_install_date: time(tag_pid::FIRST_INSTALL_DATE),
            kept_at_uninstall: text(tag_pid::KEPT_AT_UNINSTALL),
        };
        let any = tag.record_id.is_some()
            || tag.created_by.is_some()
            || tag.install_time.is_some()
            || packages.is_some()
            || tag.inf_sha256.is_some()
            || tag.arch.is_some()
            || created
            || tag.first_install_date.is_some()
            || tag.kept_at_uninstall.is_some();
        any.then_some(tag)
    }

    /// What [`super::ownership`] needs of it.
    #[must_use]
    pub fn ownership_tag(&self) -> Tag {
        Tag {
            record_id: self.record_id.clone(),
            created_by_crossfx: self.created_by_crossfx,
            first_install_date: self.first_install_date,
        }
    }

    /// The record a later CrossFX rebuilds from this tag (row 4: a devnode with CrossFX's tag but
    /// no record), for the devnode `instance` with its live facts. `None` without a `RecordId`.
    #[must_use]
    pub fn rebuild_record(
        &self,
        instance: &str,
        device_install_date: Option<u64>,
        device_driver_inf_path: Option<&str>,
    ) -> Option<RecordData> {
        let arch = self.arch.clone().unwrap_or_else(|| "x64".to_owned());
        let mut record = RecordData::new(self.record_id.as_deref()?, &arch);
        record.state = Some(RecordState::Installed);
        record.device_instance_id = Some(instance.to_owned());
        record.packages.clone_from(&self.packages);
        record.device_first_install_date = self.first_install_date;
        record.device_install_date = device_install_date;
        record.device_driver_inf_path = device_driver_inf_path.map(str::to_owned);
        record.installed_by.clone_from(&self.created_by);
        record.installed_at = self.install_time.map(filetime_to_iso);
        Some(record)
    }
}

/// Which of FxSound LLC's drivers a `FoundBefore` or plan line names: `fxvad` or `dfx`.
#[must_use]
pub const fn kind_key(kind: DriverKind) -> &'static str {
    match kind {
        DriverKind::Fxvad => "fxvad",
        DriverKind::Dfx => "dfx",
    }
}
