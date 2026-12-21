//! Every system call the helper makes, behind one trait: the real one is `crate::win`, the tests'
//! is `crate::fake`. The engine (`crate::engine`) is written against this trait only, so that each
//! row of the decision table, each crash point and each undo is tested on a fake system (T-U3–T-U5,
//! T-U25, T-U27, T-U29) and nothing in a test suite touches the real devices, the driver store or
//! `HKLM`.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossfx_core::fxvad::{Role, TagValue};
use crossfx_hardening::Refusal;
use crossfx_hardening::journal::{JournalError, JournalStore};

use crate::facts::{Arch, DevnodeInfo, Platform, ProductQuery, StagedPackage};

/// A system call failed: the call and its Windows error code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsError {
    /// What was being done, `SetupCopyOEMInfW`.
    pub call: &'static str,
    /// The Windows error code (or an `HRESULT`'s bits).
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

/// What staging a package (`SetupCopyOEMInfW`) gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    /// The published name, `oem42.inf`.
    pub published_name: String,
    /// Whether this call added it (`false`: an identical package was already staged,
    /// `ERROR_FILE_EXISTS`).
    pub added: bool,
}

/// Which driver `DiInstallDevice` installs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverChoice {
    /// `NULL`: the best match already in the store (rows 8 and 11), so that a newer staged FxSound
    /// package wins over CrossFX's.
    BestInStore,
    /// The bundled INF's driver node (row 7's targeted update).
    Bundled(PathBuf),
}

/// Whether a step asked for a restart.
pub type RebootNeeded = bool;

/// The signed-in user of the helper's own session (driver design rev 3 §3.2 item 9,
/// `DefaultsUser`): `WTSQuerySessionInformationW(WTS_CURRENT_SESSION)`'s user and domain, then
/// `LookupAccountNameW`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionUser {
    /// The account's SID, `S-1-5-21-…`.
    Sid(String),
    /// Nobody is signed in to the session (session 0, a deployment tool).
    Empty,
    /// A user name `LookupAccountNameW` could not resolve.
    Unresolved(String),
}

/// The helper's view of the system.
pub trait Os {
    // ---- read-only facts ----

    /// Windows Installer on FxSound's UpgradeCode.
    fn fxsound_product(&mut self) -> ProductQuery;
    /// Whether a process whose image name is `FxSound.exe` (any case, any folder) runs.
    fn fxsound_process(&mut self) -> bool;
    /// Whether a process whose image name is `crossfx.exe` (any case, any folder) runs in a
    /// session nobody is at: not this process's own, and not an active one
    /// ([`crate::facts::crossfx_in_an_unattended_session`]). An unreadable process list counts as
    /// running.
    fn crossfx_unattended(&mut self) -> bool;
    /// The native machine.
    fn native_arch(&mut self) -> Arch;
    /// The platform facts `plan` reports.
    fn platform(&mut self) -> Platform;
    /// Every devnode of FxSound LLC's drivers, present or not, classified by
    /// `crossfx_core::fxvad::classify`.
    ///
    /// # Errors
    /// The enumeration failed.
    fn devnodes(&mut self) -> Result<Vec<DevnodeInfo>, OsError>;
    /// The packages in the driver store that match `ROOT\FXVAD`, read through an in-memory element
    /// that is never registered.
    ///
    /// # Errors
    /// The read failed.
    fn staged_packages(&mut self) -> Result<Vec<StagedPackage>, OsError>;
    /// The devnode `instance` read again, present or not; `None` when no such devnode exists.
    ///
    /// # Errors
    /// The read failed.
    fn devnode(&mut self, instance: &str) -> Result<Option<DevnodeInfo>, OsError>;
    /// The SHA-256 of the file `path`; `None` when it is absent.
    ///
    /// # Errors
    /// The file is there but cannot be read.
    fn file_sha256(&mut self, path: &Path) -> Result<Option<String>, OsError>;
    /// The SHA-256 of `%windir%\INF\<published>`; `None` when it is absent.
    ///
    /// # Errors
    /// The file is there but cannot be read.
    fn published_inf_sha256(&mut self, published: &str) -> Result<Option<String>, OsError>;
    /// The SHA-256 of the catalog in the driver store folder of `published`
    /// (`SetupGetInfDriverStoreLocation`); `None` when it cannot be found.
    ///
    /// # Errors
    /// The read failed.
    fn store_catalog_sha256(&mut self, published: &str) -> Result<Option<String>, OsError>;
    /// Now, as a UTC FILETIME.
    fn now(&mut self) -> u64;
    /// A fresh GUID, `{…}`, for a new `RecordId`.
    fn new_record_id(&mut self) -> String;

    // ---- the default devices (D28), read only ----

    /// The id of the default render endpoint of `role` in this process's view
    /// (`GetDefaultAudioEndpoint(eRender, role)`); `None` when the role has none.
    ///
    /// # Errors
    /// The read failed.
    fn default_render(&mut self, role: Role) -> Result<Option<String>, OsError>;
    /// Whether the render endpoint `id` exists and is active (`DEVICE_STATE_ACTIVE`).
    fn endpoint_active(&mut self, id: &str) -> bool;
    /// The id of the render endpoint whose parent devnode is `instance`, an active one first;
    /// `None` when it has none.
    fn endpoint_of(&mut self, instance: &str) -> Option<String>;
    /// Rev 2 §3.7's settle window: wait until no default-change notification has come for
    /// `quiet`, at most `bound`. Whether it settled (`false`: the bound ended it).
    fn settle_defaults(&mut self, quiet: Duration, bound: Duration) -> bool;
    /// The signed-in user of this process's session.
    fn session_user(&mut self) -> SessionUser;
    /// The user SID of this process's own token (`GetTokenInformation(TokenUser)`); `None` when
    /// it cannot be read.
    fn token_user(&mut self) -> Option<String>;

    // ---- the preconditions of a change ----

    /// E0's preconditions, once per run, before anything changes: elevated, in its place, the
    /// single-run lock taken within `remaining` (held until the run ends). Gives the image's
    /// folder, which holds `drivers\fxvad\<arch>\`.
    ///
    /// # Errors
    /// The refusal (exit 10, or 13 for a busy lock).
    fn begin_change(&mut self, remaining: Duration) -> Result<PathBuf, Refusal>;

    // ---- changes ----

    /// E1: `SetupCopyOEMInfW(inf, NULL, SPOST_PATH, SP_COPY_NOOVERWRITE)`.
    ///
    /// # Errors
    /// The package was refused.
    fn stage(&mut self, inf: &Path) -> Result<Staged, OsError>;
    /// E2, first half: an in-memory element of the INF's class with a generated id
    /// (`SetupDiCreateDeviceInfo(…, DICD_GENERATE_ID)`); gives its instance id. Nothing is
    /// registered yet.
    ///
    /// # Errors
    /// The element could not be made.
    fn create_element(&mut self, inf: Option<&Path>) -> Result<String, OsError>;
    /// E2, second half: `SPDRP_HARDWAREID = "ROOT\FXVAD\0\0"`, then `DIF_REGISTERDEVICE`.
    ///
    /// # Errors
    /// Either call failed; the element is not registered.
    fn register_element(&mut self) -> Result<(), OsError>;
    /// Drop the in-memory element without registering it.
    fn discard_element(&mut self);
    /// Write tag properties on the devnode `instance` (`SetupDiSetDevicePropertyW`).
    ///
    /// # Errors
    /// A property could not be written.
    fn write_tag(&mut self, instance: &str, properties: &[(u32, TagValue)]) -> Result<(), OsError>;
    /// E4: `DiInstallDevice` on that devnode alone.
    ///
    /// # Errors
    /// The install failed.
    fn install_driver(
        &mut self,
        instance: &str,
        driver: &DriverChoice,
    ) -> Result<RebootNeeded, OsError>;
    /// `CMP_WaitNoPendingInstallEvents`, bounded; whether PnP went idle in time.
    fn wait_pnp_idle(&mut self, timeout: Duration) -> bool;
    /// Wait up to `timeout` for a render endpoint in any state whose parent is `instance`.
    fn wait_render_endpoint(&mut self, instance: &str, timeout: Duration) -> bool;
    /// `DiUninstallDevice` on the devnode `instance`.
    ///
    /// # Errors
    /// The removal failed.
    fn uninstall_device(&mut self, instance: &str) -> Result<RebootNeeded, OsError>;
    /// `DiRollbackDriver` on the devnode `instance`.
    ///
    /// # Errors
    /// The rollback failed.
    fn rollback_driver(&mut self, instance: &str) -> Result<RebootNeeded, OsError>;
    /// `SetupUninstallOEMInfW(published, 0)`: refused while any device uses it.
    ///
    /// # Errors
    /// The package was not removed.
    fn uninstall_package(&mut self, published: &str) -> Result<(), OsError>;
    /// Make the render endpoint `id` the default of `role` (`IPolicyConfig::SetDefaultEndpoint`,
    /// through `crossfx-policy`): E6's put-back of a role Windows moved to the new endpoint.
    ///
    /// # Errors
    /// The policy refused.
    fn set_default_render(&mut self, id: &str, role: Role) -> Result<(), OsError>;
    /// `HKLM\SOFTWARE\CrossFX` `FxvadOutcome` and `FxvadOutcomeTime`, outside the record.
    ///
    /// # Errors
    /// The values could not be written.
    fn write_outcome(&mut self, code: u32, time: u64) -> Result<(), OsError>;
    /// `HKLM\SOFTWARE\CrossFX` `FxvadDeclined = 1` ([`crossfx_core::fxvad::FXVAD_DECLINED`]): the
    /// user removed the driver or declined it; installers do not restore it automatically.
    fn fx_vad_declined(&mut self) -> bool;
    /// Write `FxvadDeclined` (1 or 0) under `HKLM\SOFTWARE\CrossFX`.
    ///
    /// # Errors
    /// The value could not be written.
    fn set_fx_vad_declined(&mut self, declined: bool) -> Result<(), OsError>;
}

/// Where the record lives: the hardening crate's protected key (`crate::win`) or a fake.
pub trait RecordStore: JournalStore {
    /// Delete the record's key: the record exists only while CrossFX owns something.
    ///
    /// # Errors
    /// The key could not be deleted.
    fn remove_key(&mut self) -> Result<(), JournalError>;
}
