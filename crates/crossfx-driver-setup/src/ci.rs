//! The helper's CI-only parts (driver design rev 2 §6.3 and its W2 row, which rev 3's W2 row takes
//! over as "as rev 2 W2, plus"): what the legs T-C0, T-C5 and T-C6 of `ci.yml`'s
//! `windows-driver-legs` job need, and nothing a packaged helper ever does.
//!
//! - **`ci-faults`** (T-C5): `install --ci-fault-after <point>` ends the process right after one of
//!   `install`'s crash points — the five T-U4 injects on the fake system ([`FaultPoint`]) — as a
//!   crash would (`TerminateProcess`, exit [`FAULT_EXIT`]); the next run has to finish or undo it.
//! - **`ci-server-accept`** (T-C0's branch A): Windows Server never loads the attestation-signed
//!   driver, so E5 sees it bound with problem code 52 or 39. A build with this feature takes that
//!   as E5's success, on a server only ([`server_accepts`]), so that the success, idempotency,
//!   record and removal paths run against the real package. Its flag `--ci-probe` (T-C0's probe)
//!   turns the acceptance off for one run, which then ends where Server refuses: staging (E1) or
//!   a problem code after E4, and the leg picks the branch from that line.
//! - **`ci-foreign-devnode`** builds `examples/foreign-devnode.rs` (T-C6), whose guards are
//!   [`foreign_devnode_guard`] and [`removable_foreign_devnode`].
//!
//! The packaged helper is built without any of them: its parser refuses both flags (T-B4,
//! `build-windows.ps1` runs it so), its `--version` says `CrossFX <version>` only, and it holds no
//! `MARKER`. The build script refuses every one of these features under
//! `CROSSFX_RELEASE_BUILD=1`, as `crossfx-app`'s refuses `crash-test` (T-B10). The CI-only binaries
//! are built by `ci.yml` alone, into `target-ci`, and never uploaded.
//!
//! Everything here is pure or generic over [`Os`], so the unit tests run it on the fake system in
//! every build; only `main` (behind the features) and the example act on the real one.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crossfx_core::fxvad::{Role, TagValue};
use crossfx_hardening::Refusal;

use crate::facts::{Arch, DevnodeInfo, Platform, ProductQuery, StagedPackage, TagState};
use crate::os::{DriverChoice, Os, OsError, RebootNeeded, SessionUser, Staged};

/// The words a CI-only build carries in its `--version` line and nowhere else: `build-windows.ps1`
/// scans every file the installers pack for them (T-B4), as T-B10 scans for the crash-test build's.
#[cfg(any(
    feature = "ci-faults",
    feature = "ci-server-accept",
    feature = "ci-foreign-devnode"
))]
pub const MARKER: &str = "CROSSFX_CI_ONLY_HELPER";

/// `--ci-fault-after <point>` (`ci-faults`).
pub const FAULT_FLAG: &str = "--ci-fault-after";
/// `--ci-probe` (`ci-server-accept`).
pub const PROBE_FLAG: &str = "--ci-probe";
/// The exit code of a run ended by an injected fault: none of the helper's own (`Exit`), below
/// 256 for every shell.
pub const FAULT_EXIT: u32 = 250;
/// The problem codes Windows Server gives an attestation-signed driver it does not load: 52
/// (`CM_PROB_UNSIGNED_DRIVER`) and 39 (`CM_PROB_DRIVER_FAILED_LOAD`) (rev 2 §6.3).
pub const SERVER_PROBLEMS: [u32; 2] = [52, 39];

/// A crash point of `install`: right after one of its changing calls, as T-U4 aborts the fake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaultPoint {
    /// After E1, `SetupCopyOEMInfW`.
    Stage,
    /// After E2's first half: the element made, its instance id recorded.
    Create,
    /// After `DIF_REGISTERDEVICE`.
    Register,
    /// After E3's tag.
    Tag,
    /// After E4, `DiInstallDevice`.
    Install,
}

impl FaultPoint {
    /// Every point, in `install`'s order (driver-legs.ps1's T-C5 walks the same list).
    pub const ALL: [Self; 5] = [
        Self::Stage,
        Self::Create,
        Self::Register,
        Self::Tag,
        Self::Install,
    ];

    /// The point's name on the command line.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Stage => "stage",
            Self::Create => "create",
            Self::Register => "register",
            Self::Tag => "tag",
            Self::Install => "install",
        }
    }

    /// The point named `text`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|point| point.name() == text)
    }
}

/// The CI-only flags of one command line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Flags {
    /// `--ci-fault-after <point>`.
    pub fault_after: Option<FaultPoint>,
    /// `--ci-probe`.
    pub probe: bool,
}

/// What this build has of the CI-only features.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Build {
    /// `ci-faults`.
    pub faults: bool,
    /// `ci-server-accept`.
    pub server_accept: bool,
}

impl Build {
    /// This binary's features.
    #[must_use]
    pub const fn this() -> Self {
        Self {
            faults: cfg!(feature = "ci-faults"),
            server_accept: cfg!(feature = "ci-server-accept"),
        }
    }
}

/// Take the CI-only flags of `build`'s features out of `args` (the arguments after the program's
/// name). A flag of a feature the build does not have stays where it is, and `cli::parse` then
/// refuses it like any other unknown switch: that is the packaged helper's T-B4.
///
/// # Errors
/// A flag of this build given twice, without its value, with an unknown point, or with another
/// verb than `install`.
pub fn take_flags(args: &mut Vec<String>, build: Build) -> Result<Flags, String> {
    let mut flags = Flags::default();
    let mut index = 0;
    let mut taken = false;
    while index < args.len() {
        if build.faults && args[index] == FAULT_FLAG {
            let value = args
                .get(index + 1)
                .ok_or_else(|| format!("{FAULT_FLAG} needs a point"))?;
            let point = FaultPoint::parse(value).ok_or_else(|| {
                format!(
                    "{FAULT_FLAG} {value:?}: the points are {}",
                    FaultPoint::ALL.map(FaultPoint::name).join(", ")
                )
            })?;
            if flags.fault_after.replace(point).is_some() {
                return Err(format!("{FAULT_FLAG} given twice"));
            }
            args.drain(index..index + 2);
            taken = true;
        } else if build.server_accept && args[index] == PROBE_FLAG {
            if flags.probe {
                return Err(format!("{PROBE_FLAG} given twice"));
            }
            flags.probe = true;
            args.remove(index);
            taken = true;
        } else {
            index += 1;
        }
    }
    if taken && args.first().map(String::as_str) != Some("install") {
        return Err(format!("only install takes {FAULT_FLAG} and {PROBE_FLAG}"));
    }
    Ok(flags)
}

/// Whether E5 takes `devnode` as installed although it did not start: only in a build with
/// `ci-server-accept` (`accept`, which `--ci-probe` turns off), only on a server
/// (`platform.workstation` read as `false`), only for a present devnode bound to a driver whose
/// problem code is 52 or 39. The bound driver's identity and version are E5's own checks after it.
#[must_use]
pub fn server_accepts(accept: bool, platform: &Platform, devnode: &DevnodeInfo) -> Option<u32> {
    let problem = devnode.problem?;
    (accept
        && platform.workstation == Some(false)
        && devnode.present
        && devnode.driver.is_some()
        && SERVER_PROBLEMS.contains(&problem))
    .then_some(problem)
}

// ---- T-C5: a fault after each crash point ----------------------------------------------------------

/// An [`Os`] that ends the run right after the call of `point` succeeded, by `abort` — a panic in
/// the tests, `TerminateProcess` in the CI-only binary. Every other call goes to `inner` as it is.
pub struct Faulting<'a, O: Os> {
    inner: &'a mut O,
    point: FaultPoint,
    abort: fn(FaultPoint) -> !,
}

impl<'a, O: Os> Faulting<'a, O> {
    /// `inner`, ended after `point` by `abort`.
    pub fn new(inner: &'a mut O, point: FaultPoint, abort: fn(FaultPoint) -> !) -> Self {
        Self {
            inner,
            point,
            abort,
        }
    }

    fn after<T>(&self, point: FaultPoint, result: Result<T, OsError>) -> Result<T, OsError> {
        if result.is_ok() && point == self.point {
            (self.abort)(point);
        }
        result
    }
}

impl<O: Os> Os for Faulting<'_, O> {
    fn fxsound_product(&mut self) -> ProductQuery {
        self.inner.fxsound_product()
    }
    fn fxsound_process(&mut self) -> bool {
        self.inner.fxsound_process()
    }
    fn crossfx_unattended(&mut self) -> bool {
        self.inner.crossfx_unattended()
    }
    fn native_arch(&mut self) -> Arch {
        self.inner.native_arch()
    }
    fn platform(&mut self) -> Platform {
        self.inner.platform()
    }
    fn devnodes(&mut self) -> Result<Vec<DevnodeInfo>, OsError> {
        self.inner.devnodes()
    }
    fn staged_packages(&mut self) -> Result<Vec<StagedPackage>, OsError> {
        self.inner.staged_packages()
    }
    fn devnode(&mut self, instance: &str) -> Result<Option<DevnodeInfo>, OsError> {
        self.inner.devnode(instance)
    }
    fn file_sha256(&mut self, path: &Path) -> Result<Option<String>, OsError> {
        self.inner.file_sha256(path)
    }
    fn published_inf_sha256(&mut self, published: &str) -> Result<Option<String>, OsError> {
        self.inner.published_inf_sha256(published)
    }
    fn store_catalog_sha256(&mut self, published: &str) -> Result<Option<String>, OsError> {
        self.inner.store_catalog_sha256(published)
    }
    fn now(&mut self) -> u64 {
        self.inner.now()
    }
    fn new_record_id(&mut self) -> String {
        self.inner.new_record_id()
    }
    fn default_render(&mut self, role: Role) -> Result<Option<String>, OsError> {
        self.inner.default_render(role)
    }
    fn endpoint_active(&mut self, id: &str) -> bool {
        self.inner.endpoint_active(id)
    }
    fn endpoint_of(&mut self, instance: &str) -> Option<String> {
        self.inner.endpoint_of(instance)
    }
    fn settle_defaults(&mut self, quiet: Duration, bound: Duration) -> bool {
        self.inner.settle_defaults(quiet, bound)
    }
    fn session_user(&mut self) -> SessionUser {
        self.inner.session_user()
    }
    fn token_user(&mut self) -> Option<String> {
        self.inner.token_user()
    }
    fn begin_change(&mut self, remaining: Duration) -> Result<PathBuf, Refusal> {
        self.inner.begin_change(remaining)
    }
    fn stage(&mut self, inf: &Path) -> Result<Staged, OsError> {
        let result = self.inner.stage(inf);
        self.after(FaultPoint::Stage, result)
    }
    fn create_element(&mut self, inf: Option<&Path>) -> Result<String, OsError> {
        let result = self.inner.create_element(inf);
        self.after(FaultPoint::Create, result)
    }
    fn register_element(&mut self) -> Result<(), OsError> {
        let result = self.inner.register_element();
        self.after(FaultPoint::Register, result)
    }
    fn discard_element(&mut self) {
        self.inner.discard_element();
    }
    fn write_tag(&mut self, instance: &str, properties: &[(u32, TagValue)]) -> Result<(), OsError> {
        let result = self.inner.write_tag(instance, properties);
        self.after(FaultPoint::Tag, result)
    }
    fn install_driver(
        &mut self,
        instance: &str,
        driver: &DriverChoice,
    ) -> Result<RebootNeeded, OsError> {
        let result = self.inner.install_driver(instance, driver);
        self.after(FaultPoint::Install, result)
    }
    fn wait_pnp_idle(&mut self, timeout: Duration) -> bool {
        self.inner.wait_pnp_idle(timeout)
    }
    fn wait_render_endpoint(&mut self, instance: &str, timeout: Duration) -> bool {
        self.inner.wait_render_endpoint(instance, timeout)
    }
    fn uninstall_device(&mut self, instance: &str) -> Result<RebootNeeded, OsError> {
        self.inner.uninstall_device(instance)
    }
    fn rollback_driver(&mut self, instance: &str) -> Result<RebootNeeded, OsError> {
        self.inner.rollback_driver(instance)
    }
    fn uninstall_package(&mut self, published: &str) -> Result<(), OsError> {
        self.inner.uninstall_package(published)
    }
    fn set_default_render(&mut self, id: &str, role: Role) -> Result<(), OsError> {
        self.inner.set_default_render(id, role)
    }
    fn write_outcome(&mut self, code: u32, time: u64) -> Result<(), OsError> {
        self.inner.write_outcome(code, time)
    }

    fn fx_vad_declined(&mut self) -> bool {
        self.inner.fx_vad_declined()
    }

    fn set_fx_vad_declined(&mut self, declined: bool) -> Result<(), OsError> {
        self.inner.set_fx_vad_declined(declined)
    }
}

// ---- T-C6: the foreign-devnode tool's guards -------------------------------------------------------

/// What the foreign-devnode tool reads before it creates anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolFacts {
    /// `GITHUB_ACTIONS`.
    pub github_actions: Option<String>,
    /// `RUNNER_ENVIRONMENT`.
    pub runner_environment: Option<String>,
    /// Windows Installer on FxSound's UpgradeCode.
    pub fxsound_product: ProductQuery,
    /// Whether a process named `FxSound.exe` runs.
    pub fxsound_process: bool,
    /// Every FXVAD or DFX devnode, present or not.
    pub devnodes: Vec<DevnodeInfo>,
}

/// The runner half of the tool's guards (rev 2 §6.3, R29): `GITHUB_ACTIONS` is `true` and
/// `RUNNER_ENVIRONMENT` is `github-hosted`, both exactly.
///
/// # Errors
/// Why this is not a throw-away GitHub-hosted runner.
pub fn hosted_runner(
    github_actions: Option<&str>,
    runner_environment: Option<&str>,
) -> Result<(), String> {
    if github_actions != Some("true") || runner_environment != Some("github-hosted") {
        return Err(format!(
            "this tool runs only on a throw-away GitHub-hosted runner (GITHUB_ACTIONS = {github_actions:?}, \
             RUNNER_ENVIRONMENT = {runner_environment:?})"
        ));
    }
    Ok(())
}

/// Every guard before the tool creates its devnode (rev 2 §6.3, R29): a hosted runner, FxSound's
/// UpgradeCode registered nowhere (a per-user registration or a failed query refuse too),
/// `FxSound.exe` not running, and no FXVAD or DFX devnode at all, present or not.
///
/// # Errors
/// The first guard that does not hold.
pub fn foreign_devnode_guard(facts: &ToolFacts) -> Result<(), String> {
    hosted_runner(
        facts.github_actions.as_deref(),
        facts.runner_environment.as_deref(),
    )?;
    if facts.fxsound_product != ProductQuery::NotInstalled {
        return Err(format!(
            "FxSound's UpgradeCode is not clearly unregistered ({:?}): nothing is created",
            facts.fxsound_product
        ));
    }
    if facts.fxsound_process {
        return Err("a program named FxSound.exe runs: nothing is created".into());
    }
    if let Some(first) = facts.devnodes.first() {
        return Err(format!(
            "{} FXVAD or DFX devnode(s) exist already ({} first): nothing is created",
            facts.devnodes.len(),
            first.instance_id
        ));
    }
    Ok(())
}

/// Whether the tool may remove `devnode`, the instance it recorded as `created`: the same instance
/// id, still without a driver and without CrossFX's tag, and its hardware ids exactly the one the
/// tool wrote (`crossfx_core::fxvad::HARDWARE_ID`, as spelt there). Anything else is
/// someone else's, or changed since, and stays.
///
/// # Errors
/// Why it stays.
pub fn removable_foreign_devnode(created: &str, devnode: &DevnodeInfo) -> Result<(), String> {
    if !devnode.instance_id.eq_ignore_ascii_case(created) {
        return Err(format!(
            "{} is not the instance this tool created ({created})",
            devnode.instance_id
        ));
    }
    if devnode.driver.is_some() {
        return Err(format!(
            "{created} has a driver installed on it since it was created: it stays"
        ));
    }
    if !matches!(devnode.tag, TagState::Absent) {
        return Err(format!(
            "{created} carries or may carry CrossFX's tag: it stays"
        ));
    }
    if devnode.hardware_ids != [crossfx_core::fxvad::HARDWARE_ID] {
        return Err(format!(
            "{created}'s hardware ids are {:?}, not the one this tool wrote: it stays",
            devnode.hardware_ids
        ));
    }
    Ok(())
}
