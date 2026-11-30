//! Every system call the helper makes, behind one trait: the real one is `crate::win`, the tests'
//! is `crate::fake`. The engine (`crate::engine`) is written against this trait only, so that each
//! row of the decision table, each crash point and each undo is tested on a fake system (T-U3–T-U5,
//! T-U25, T-U27, T-U29) and nothing in a test suite touches the real devices, the driver store or
//! `HKLM`.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossfx_core::fxvad::TagValue;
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

/// The helper's view of the system.
pub trait Os {
    // ---- read-only facts ----

    /// Windows Installer on FxSound's UpgradeCode.
    fn fxsound_product(&mut self) -> ProductQuery;
    /// Whether a process whose image name is `FxSound.exe` (any case, any folder) runs.
    fn fxsound_process(&mut self) -> bool;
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
    /// `HKLM\SOFTWARE\CrossFX` `FxvadOutcome` and `FxvadOutcomeTime`, outside the record.
    ///
    /// # Errors
    /// The values could not be written.
    fn write_outcome(&mut self, code: u32, time: u64) -> Result<(), OsError>;
}

/// Where the record lives: the hardening crate's protected key (`crate::win`) or a fake.
pub trait RecordStore: JournalStore {
    /// Delete the record's key: the record exists only while CrossFX owns something.
    ///
    /// # Errors
    /// The key could not be deleted.
    fn remove_key(&mut self) -> Result<(), JournalError>;
}
