//! A fake system for the helper's tests: devnodes, a driver store, files and a record in memory,
//! every call logged, any call made to fail, and an abort ("crash") after any call — a panic the
//! test catches, which leaves the fake as the system would be after the release build aborted
//! there.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use crossfx_core::fxvad::{DriverKind, DriverVer, RegValue, Role, TagData, TagValue};
use crossfx_hardening::Refusal;
use crossfx_hardening::deadline::Clock;
use crossfx_hardening::journal::{JournalError, JournalStore};

use crate::facts::{
    Arch, BoundDriver, DevnodeInfo, Platform, ProductQuery, StagedPackage, TagState,
};
use crate::os::{DriverChoice, Os, OsError, RebootNeeded, RecordStore, SessionUser, Staged};
use crate::package::{EarlierPin, PackageFile, Pins};

/// The image the fake's place check gives.
pub const IMAGE: &str = r"C:\Program Files\CrossFX\crossfx-driver-setup.exe";

/// The fake package's bytes: the INF's pin is the manifest's placed hash, the others are made up.
pub const SYS_SHA: &str = "1111111111111111111111111111111111111111111111111111111111111111";
/// The fake catalog's pin.
pub const CAT_SHA: &str = "2222222222222222222222222222222222222222222222222222222222222222";

/// The pins of the fake package.
pub static FAKE_FILES: [PackageFile; 3] = [
    PackageFile {
        role: "inf",
        arch: "x64",
        install_as: "drivers/fxvad/x64/fxvad.inf",
        sha256: "ba175cfddd91b87bdda3f1df2a70249e1742e846b843381eb0438b70f91a110a",
        size: 5334,
    },
    PackageFile {
        role: "sys",
        arch: "x64",
        install_as: "drivers/fxvad/x64/fxvad.sys",
        sha256: SYS_SHA,
        size: 326_656,
    },
    PackageFile {
        role: "cat",
        arch: "x64",
        install_as: "drivers/fxvad/x64/fxvadntamd64.cat",
        sha256: CAT_SHA,
        size: 10_590,
    },
];

/// The fake package's pins.
#[must_use]
pub fn pins() -> Pins {
    Pins(&FAKE_FILES, &FAKE_EARLIER)
}

/// The fake history: one package an earlier CrossFX bundled (pc8).
pub static FAKE_EARLIER: [EarlierPin; 1] = [EarlierPin {
    arch: "x64",
    version: "13.0.0.0",
    inf_sha256: OLD_INF_SHA,
    cat_sha256: OLD_CAT_SHA,
}];

/// The earlier package's placed INF.
pub const OLD_INF_SHA: &str = "3333333333333333333333333333333333333333333333333333333333333333";
/// The earlier package's catalog.
pub const OLD_CAT_SHA: &str = "4444444444444444444444444444444444444444444444444444444444444444";

/// The INF's placed hash.
pub const INF_SHA: &str = "ba175cfddd91b87bdda3f1df2a70249e1742e846b843381eb0438b70f91a110a";

/// The signed-in user of the fake machine (and, by default, the helper's own token user).
pub const OWNER_SID: &str = "S-1-5-21-1-2-3-1001";
/// The fake machine's speakers: console and multimedia before the install.
pub const SPEAKERS: &str = "{0.0.0.00000000}.{5eaf0001-0000-4000-8000-000000000001}";
/// The fake machine's headset: communications before the install.
pub const HEADSET: &str = "{0.0.0.00000000}.{5eaf0002-0000-4000-8000-000000000002}";

/// The render endpoint the fake gives the devnode `instance` once its driver works.
#[must_use]
pub fn endpoint_of_devnode(instance: &str) -> String {
    let digits: String = instance.chars().filter(char::is_ascii_digit).collect();
    format!("{{0.0.0.00000000}}.{{fxfxfxfx-0000-4000-8000-{digits:0>12}}}")
}

fn slot(role: Role) -> usize {
    match role {
        Role::Console => 0,
        Role::Multimedia => 1,
        Role::Communications => 2,
    }
}

/// The bundle's (date, version).
#[must_use]
pub fn bundle() -> DriverVer {
    DriverVer::parse_inf("03/17/2021,14.1.0.0").expect("the bundle")
}

/// One staged package of the fake store, with its bytes' hashes.
#[derive(Debug, Clone)]
pub struct StoreEntry {
    pub package: StagedPackage,
    pub inf_sha: String,
    pub cat_sha: String,
}

/// How the fake's E4 ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallEnds {
    /// Started, an endpoint appears.
    Works,
    /// Windows asks for a restart.
    Reboot,
    /// The driver does not load: problem code 10.
    Code10,
    /// Started, but no endpoint appears.
    NoEndpoint,
    /// Bound, but Windows does not load it: Windows Server's problem code for an
    /// attestation-signed driver (52 or 39; the CI-only acceptance, `crate::ci`).
    NotLoaded(u32),
}

/// The fake system.
#[derive(Debug)]
pub struct Fake {
    pub product: ProductQuery,
    pub process: bool,
    /// A `crossfx.exe` runs in a session nobody is at ([`Os::crossfx_unattended`]).
    pub crossfx_unattended: bool,
    pub native: Arch,
    pub platform: Platform,
    pub devnodes: Vec<DevnodeInfo>,
    pub store: Vec<StoreEntry>,
    /// Files beside the helper, by path: their SHA-256.
    pub files: BTreeMap<PathBuf, String>,
    pub elevated: bool,
    pub in_place: bool,
    pub lock_busy: bool,
    pub element: Option<String>,
    pub next_instance: u32,
    pub next_oem: u32,
    /// Every call, in order; the changing ones start with `!`.
    pub calls: Vec<String>,
    /// A call (its log name) that fails.
    pub fail: Option<&'static str>,
    /// A call (its log name) after which the run aborts.
    pub crash_after: Option<&'static str>,
    /// FILETIME now; advances by one second per call.
    pub now: u64,
    pub outcome: Vec<(u32, u64)>,
    /// `FxvadDeclined = 1` under `HKLM\SOFTWARE\CrossFX`.
    pub declined: bool,
    pub install_ends: InstallEnds,
    /// The fake's monotonic clock, shared with [`FakeClock`].
    pub clock: Rc<Cell<Duration>>,
    /// A call (its log name) that takes 200 s of the clock.
    pub slow: Option<&'static str>,
    pub next_guid: u32,
    /// The default render endpoint of each role, in `Role::ALL`'s order.
    pub defaults: [Option<String>; 3],
    /// Every render endpoint the defaults may name: id → active.
    pub endpoints: BTreeMap<String, bool>,
    /// The roles Windows gives a new endpoint when its driver starts (#701: all three).
    pub move_on_arrival: Vec<Role>,
    /// The roles Windows gives the newest endpoint only during the settle window.
    pub move_in_settle: Vec<Role>,
    /// The roles whose put-back the policy accepts but Windows does not keep.
    pub restore_ignored: Vec<Role>,
    /// Whether the settle window settles (`false`: the bound ends it).
    pub settles: bool,
    /// The newest endpoint a driver brought.
    pub new_endpoint: Option<String>,
    pub session_user: SessionUser,
    pub token_user: Option<String>,
    /// What happens while this run waits for the single-run lock: another run finishing its
    /// change (pb1, pc1). Runs once, inside `begin_change`, after the token and place checks.
    pub on_begin: Option<Hook>,
    /// E4 on a restart leaves the devnode without a bound driver (`DriverInfPath` empty until
    /// the restart).
    pub reboot_binds_nothing: bool,
}

/// A change another run makes while this one waits for the lock.
pub struct Hook(pub Box<dyn FnOnce(&mut Fake)>);

impl fmt::Debug for Hook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Hook")
    }
}

/// The clock the fake advances.
#[derive(Debug, Clone)]
pub struct FakeClock(pub Rc<Cell<Duration>>);

impl Clock for FakeClock {
    fn now(&self) -> Duration {
        self.0.get()
    }
}

impl Default for Fake {
    fn default() -> Self {
        Self::new()
    }
}

impl Fake {
    /// A clean machine: no FxSound, no FxSound device, the package beside the helper.
    #[must_use]
    pub fn new() -> Self {
        let dir = Path::new(IMAGE).parent().expect("a folder").to_path_buf();
        let mut files = BTreeMap::new();
        for file in &FAKE_FILES {
            files.insert(
                dir.join(file.install_as.replace('/', "\\")),
                file.sha256.to_owned(),
            );
        }
        Self {
            product: ProductQuery::NotInstalled,
            process: false,
            crossfx_unattended: false,
            native: Arch::X64,
            platform: Platform {
                workstation: Some(true),
                audio_services: Some(true),
                secure_boot: None,
                smart_app_control: None,
            },
            devnodes: Vec::new(),
            store: Vec::new(),
            files,
            elevated: true,
            in_place: true,
            lock_busy: false,
            element: None,
            next_instance: 7,
            next_oem: 40,
            calls: Vec::new(),
            fail: None,
            crash_after: None,
            now: 133_900_000_000_000_000,
            outcome: Vec::new(),
            declined: false,
            install_ends: InstallEnds::Works,
            clock: Rc::new(Cell::new(Duration::ZERO)),
            slow: None,
            next_guid: 1,
            defaults: [
                Some(SPEAKERS.into()),
                Some(SPEAKERS.into()),
                Some(HEADSET.into()),
            ],
            endpoints: [(SPEAKERS.to_owned(), true), (HEADSET.to_owned(), true)]
                .into_iter()
                .collect(),
            move_on_arrival: Role::ALL.to_vec(),
            move_in_settle: Vec::new(),
            restore_ignored: Vec::new(),
            settles: true,
            new_endpoint: None,
            session_user: SessionUser::Sid(OWNER_SID.into()),
            token_user: Some(OWNER_SID.into()),
            on_begin: None,
            reboot_binds_nothing: false,
        }
    }

    /// The fake's clock.
    #[must_use]
    pub fn clock(&self) -> FakeClock {
        FakeClock(Rc::clone(&self.clock))
    }

    /// The changing calls made, in order.
    #[must_use]
    pub fn changes(&self) -> Vec<String> {
        self.calls
            .iter()
            .filter(|c| c.starts_with('!'))
            .cloned()
            .collect()
    }

    /// Log `name`, take its time, and fail it if asked.
    fn call(&mut self, name: &'static str, detail: &str) -> Result<(), OsError> {
        self.calls
            .push(format!("{name} {detail}").trim_end().to_owned());
        if self.slow == Some(name) {
            self.clock.set(self.clock.get() + Duration::from_secs(200));
        }
        self.now += 10_000_000;
        if self.fail == Some(name) {
            return Err(OsError::new(name, 31));
        }
        Ok(())
    }

    /// Abort after `name`, if asked.
    fn after(&self, name: &'static str) {
        assert!(self.crash_after != Some(name), "crash after {name}");
    }

    /// A staged FxSound package of `ver`, as FxSound's own installer would leave it.
    pub fn stage_fxsound(&mut self, published: &str, ver: DriverVer, inf_sha: &str) {
        self.store.push(StoreEntry {
            package: StagedPackage {
                published_name: published.into(),
                original_name: Some("fxvad.inf".into()),
                provider: Some("FxSound".into()),
                ver: Some(ver),
            },
            inf_sha: inf_sha.into(),
            cat_sha: CAT_SHA.into(),
        });
    }

    /// Another program's devnode: FxSound's `Root\FXVAD`, working or not.
    pub fn add_other(&mut self, instance: &str, working: bool) {
        self.devnodes.push(DevnodeInfo {
            instance_id: instance.into(),
            kind: DriverKind::Fxvad,
            service: Some("FXVAD".into()),
            hardware_ids: vec![r"Root\FXVAD".into()],
            present: true,
            started: working,
            problem: (!working).then_some(10),
            driver: Some(BoundDriver {
                inf_path: "oem3.inf".into(),
                original_name: Some("fxvad.inf".into()),
                provider: Some("FxSound".into()),
                ver: Some(bundle()),
            }),
            install_date: Some(1),
            first_install_date: Some(1),
            tag: TagState::Absent,
            endpoint_disabled: false,
            render_endpoint: working,
        });
    }

    /// The devnode `instance`.
    pub fn devnode_mut(&mut self, instance: &str) -> Option<&mut DevnodeInfo> {
        self.devnodes
            .iter_mut()
            .find(|d| d.instance_id.eq_ignore_ascii_case(instance))
    }

    /// The default of `role`.
    #[must_use]
    pub fn default_of(&self, role: Role) -> Option<&str> {
        self.defaults[slot(role)].as_deref()
    }

    /// Set the default of `role`, as the user or Windows would.
    pub fn set_default_of(&mut self, role: Role, id: Option<&str>) {
        self.defaults[slot(role)] = id.map(str::to_owned);
    }

    fn best_staged(&self) -> Option<&StoreEntry> {
        self.store
            .iter()
            .filter(|e| e.package.is_fxsound())
            .max_by_key(|e| e.package.ver)
    }
}

impl Os for Fake {
    fn fxsound_product(&mut self) -> ProductQuery {
        self.calls.push("product".into());
        self.product
    }

    fn fxsound_process(&mut self) -> bool {
        self.calls.push("process".into());
        self.process
    }

    fn crossfx_unattended(&mut self) -> bool {
        self.calls.push("crossfx".into());
        self.crossfx_unattended
    }

    fn native_arch(&mut self) -> Arch {
        self.native
    }

    fn platform(&mut self) -> Platform {
        self.platform.clone()
    }

    fn devnodes(&mut self) -> Result<Vec<DevnodeInfo>, OsError> {
        self.call("devnodes", "")?;
        Ok(self.devnodes.clone())
    }

    fn staged_packages(&mut self) -> Result<Vec<StagedPackage>, OsError> {
        self.call("staged", "")?;
        Ok(self.store.iter().map(|e| e.package.clone()).collect())
    }

    fn devnode(&mut self, instance: &str) -> Result<Option<DevnodeInfo>, OsError> {
        self.call("devnode", instance)?;
        Ok(self
            .devnodes
            .iter()
            .find(|d| d.instance_id.eq_ignore_ascii_case(instance))
            .cloned())
    }

    fn file_sha256(&mut self, path: &Path) -> Result<Option<String>, OsError> {
        self.call("file", &path.display().to_string())?;
        Ok(self.files.get(path).cloned())
    }

    fn published_inf_sha256(&mut self, published: &str) -> Result<Option<String>, OsError> {
        self.call("published", published)?;
        Ok(self
            .store
            .iter()
            .find(|e| e.package.published_name.eq_ignore_ascii_case(published))
            .map(|e| e.inf_sha.clone()))
    }

    fn store_catalog_sha256(&mut self, published: &str) -> Result<Option<String>, OsError> {
        self.call("catalog", published)?;
        Ok(self
            .store
            .iter()
            .find(|e| e.package.published_name.eq_ignore_ascii_case(published))
            .map(|e| e.cat_sha.clone()))
    }

    fn now(&mut self) -> u64 {
        self.now
    }

    fn new_record_id(&mut self) -> String {
        let id = format!("{{00000000-0000-4000-8000-{:012x}}}", self.next_guid);
        self.next_guid += 1;
        id
    }

    fn default_render(&mut self, role: Role) -> Result<Option<String>, OsError> {
        self.call("default", role.key())?;
        Ok(self.defaults[slot(role)].clone())
    }

    fn endpoint_active(&mut self, id: &str) -> bool {
        self.calls.push(format!("active {id}"));
        self.endpoints
            .iter()
            .any(|(e, active)| *active && e.eq_ignore_ascii_case(id))
    }

    fn endpoint_of(&mut self, instance: &str) -> Option<String> {
        self.calls.push(format!("endpoint-of {instance}"));
        self.devnodes
            .iter()
            .any(|d| d.instance_id.eq_ignore_ascii_case(instance) && d.render_endpoint)
            .then(|| endpoint_of_devnode(instance))
    }

    fn settle_defaults(&mut self, quiet: Duration, bound: Duration) -> bool {
        self.calls.push(format!("settle {quiet:?} {bound:?}"));
        if let Some(endpoint) = self.new_endpoint.clone() {
            for role in self.move_in_settle.clone() {
                self.defaults[slot(role)] = Some(endpoint.clone());
            }
        }
        self.settles
    }

    fn session_user(&mut self) -> SessionUser {
        self.calls.push("session-user".into());
        self.session_user.clone()
    }

    fn token_user(&mut self) -> Option<String> {
        self.calls.push("token-user".into());
        self.token_user.clone()
    }

    fn begin_change(&mut self, _remaining: Duration) -> Result<PathBuf, Refusal> {
        self.calls.push("begin".into());
        if !self.elevated {
            return Err(Refusal::NotElevated);
        }
        if !self.in_place {
            return Err(Refusal::Place(
                crossfx_hardening::place::PlaceRefusal::Network {
                    path: r"\\elsewhere\x.exe".into(),
                },
            ));
        }
        // The wait for the lock: another run finishes meanwhile.
        if let Some(hook) = self.on_begin.take() {
            (hook.0)(self);
        }
        if self.lock_busy {
            return Err(Refusal::Lock(crossfx_hardening::lock::LockError::Busy));
        }
        Ok(PathBuf::from(IMAGE))
    }

    fn stage(&mut self, inf: &Path) -> Result<Staged, OsError> {
        self.call("!stage", &inf.display().to_string())?;
        let existing = self
            .store
            .iter()
            .find(|e| e.inf_sha.eq_ignore_ascii_case(INF_SHA))
            .map(|e| e.package.published_name.clone());
        let staged = if let Some(name) = existing {
            Staged {
                published_name: name,
                added: false,
            }
        } else {
            let name = format!("oem{}.inf", self.next_oem);
            self.next_oem += 1;
            self.stage_fxsound(&name, bundle(), INF_SHA);
            Staged {
                published_name: name,
                added: true,
            }
        };
        self.after("!stage");
        Ok(staged)
    }

    fn create_element(&mut self, _inf: Option<&Path>) -> Result<String, OsError> {
        self.call("!create", "")?;
        let instance = format!(r"ROOT\MEDIA\{:04}", self.next_instance);
        self.next_instance += 1;
        self.element = Some(instance.clone());
        self.after("!create");
        Ok(instance)
    }

    fn register_element(&mut self) -> Result<(), OsError> {
        self.call("!register", "")?;
        let instance = self.element.take().ok_or(OsError::new("!register", 1))?;
        self.devnodes.push(DevnodeInfo {
            instance_id: instance,
            kind: DriverKind::Fxvad,
            service: None,
            hardware_ids: vec![crossfx_core::fxvad::HARDWARE_ID.into()],
            present: true,
            started: false,
            problem: Some(28),
            driver: None,
            install_date: None,
            first_install_date: None,
            tag: TagState::Absent,
            endpoint_disabled: false,
            render_endpoint: false,
        });
        self.after("!register");
        Ok(())
    }

    fn discard_element(&mut self) {
        self.calls.push("discard".into());
        self.element = None;
    }

    fn write_tag(&mut self, instance: &str, properties: &[(u32, TagValue)]) -> Result<(), OsError> {
        self.call("!tag", instance)?;
        let devnode = self.devnode_mut(instance).ok_or(OsError::new("!tag", 13))?;
        let mut merged: BTreeMap<u32, TagValue> = match &devnode.tag {
            TagState::Read(tag) => tag.to_properties().into_iter().collect(),
            _ => BTreeMap::new(),
        };
        for (pid, value) in properties {
            merged.insert(*pid, value.clone());
        }
        devnode.tag = TagData::from_properties(|pid| merged.get(&pid).cloned())
            .map_or(TagState::Absent, TagState::Read);
        self.after("!tag");
        Ok(())
    }

    fn install_driver(
        &mut self,
        instance: &str,
        driver: &DriverChoice,
    ) -> Result<RebootNeeded, OsError> {
        self.call("!install", instance)?;
        let chosen = match driver {
            DriverChoice::BestInStore => self.best_staged().cloned(),
            DriverChoice::Bundled(_) => self
                .store
                .iter()
                .find(|e| e.inf_sha.eq_ignore_ascii_case(INF_SHA))
                .cloned(),
        };
        let Some(chosen) = chosen else {
            return Err(OsError::new("!install", 0xE000_0228));
        };
        let now = self.now;
        let ends = self.install_ends;
        let binds_nothing = self.reboot_binds_nothing;
        let devnode = self
            .devnode_mut(instance)
            .ok_or(OsError::new("!install", 13))?;
        devnode.service = Some("FXVAD".into());
        devnode.driver = Some(BoundDriver {
            inf_path: chosen.package.published_name.clone(),
            original_name: chosen.package.original_name.clone(),
            provider: chosen.package.provider.clone(),
            ver: chosen.package.ver,
        });
        devnode.install_date = Some(now);
        devnode.first_install_date.get_or_insert(now);
        match ends {
            InstallEnds::Works => {
                devnode.started = true;
                devnode.problem = None;
                devnode.render_endpoint = true;
                // The endpoint arrives, and Windows makes it the default (#701).
                let endpoint = endpoint_of_devnode(instance);
                self.endpoints.insert(endpoint.clone(), true);
                for role in self.move_on_arrival.clone() {
                    self.defaults[slot(role)] = Some(endpoint.clone());
                }
                self.new_endpoint = Some(endpoint);
            }
            InstallEnds::Reboot => {
                devnode.started = false;
                devnode.problem = Some(14);
                if binds_nothing {
                    devnode.driver = None;
                }
            }
            InstallEnds::Code10 => {
                devnode.started = false;
                devnode.problem = Some(10);
            }
            InstallEnds::NotLoaded(code) => {
                devnode.started = false;
                devnode.problem = Some(code);
            }
            InstallEnds::NoEndpoint => {
                devnode.started = true;
                devnode.problem = None;
                devnode.render_endpoint = false;
            }
        }
        self.after("!install");
        Ok(ends == InstallEnds::Reboot)
    }

    fn wait_pnp_idle(&mut self, _timeout: Duration) -> bool {
        self.calls.push("wait-idle".into());
        true
    }

    fn wait_render_endpoint(&mut self, instance: &str, _timeout: Duration) -> bool {
        self.calls.push(format!("wait-endpoint {instance}"));
        self.devnodes
            .iter()
            .any(|d| d.instance_id.eq_ignore_ascii_case(instance) && d.render_endpoint)
    }

    fn uninstall_device(&mut self, instance: &str) -> Result<RebootNeeded, OsError> {
        self.call("!uninstall-device", instance)?;
        let before = self.devnodes.len();
        self.devnodes
            .retain(|d| !d.instance_id.eq_ignore_ascii_case(instance));
        if self.devnodes.len() == before {
            return Err(OsError::new("!uninstall-device", 13));
        }
        self.after("!uninstall-device");
        Ok(false)
    }

    fn rollback_driver(&mut self, instance: &str) -> Result<RebootNeeded, OsError> {
        self.call("!rollback-driver", instance)?;
        Ok(false)
    }

    fn uninstall_package(&mut self, published: &str) -> Result<(), OsError> {
        self.call("!uninstall-package", published)?;
        let used = self.devnodes.iter().any(|d| {
            d.driver
                .as_ref()
                .is_some_and(|b| b.inf_path.eq_ignore_ascii_case(published))
        });
        if used {
            return Err(OsError::new("!uninstall-package", 0xE000_020B));
        }
        self.store
            .retain(|e| !e.package.published_name.eq_ignore_ascii_case(published));
        self.after("!uninstall-package");
        Ok(())
    }

    fn set_default_render(&mut self, id: &str, role: Role) -> Result<(), OsError> {
        self.call("!set-default", &format!("{} {id}", role.key()))?;
        if !self
            .endpoints
            .iter()
            .any(|(e, active)| *active && e.eq_ignore_ascii_case(id))
        {
            return Err(OsError::new("!set-default", 0x8007_0490));
        }
        if !self.restore_ignored.contains(&role) {
            self.defaults[slot(role)] = Some(id.to_owned());
        }
        self.after("!set-default");
        Ok(())
    }

    fn write_outcome(&mut self, code: u32, time: u64) -> Result<(), OsError> {
        self.call("!outcome", &code.to_string())?;
        self.outcome.push((code, time));
        Ok(())
    }

    fn fx_vad_declined(&mut self) -> bool {
        self.declined
    }

    fn set_fx_vad_declined(&mut self, declined: bool) -> Result<(), OsError> {
        self.call("!declined", if declined { "1" } else { "0" })?;
        self.declined = declined;
        Ok(())
    }
}

/// The values another run leaves in the key while this one waits for the lock ([`Hook`]).
pub type SwapIn = Rc<RefCell<Option<BTreeMap<String, RegValue>>>>;

/// The fake record: values in memory.
#[derive(Debug, Default, Clone)]
pub struct FakeRecord {
    pub values: BTreeMap<String, RegValue>,
    /// A value name whose write fails.
    pub fail_write: Option<&'static str>,
    /// Deleting the record's key fails.
    pub fail_remove_key: bool,
    pub key_removed: u32,
    pub writes: u32,
    /// Set by a [`Hook`]: the key as another run left it, read from then on.
    pub swap_in: Option<SwapIn>,
}

impl FakeRecord {
    /// The key as another run left it, once it has.
    fn swapped(&self) -> Option<BTreeMap<String, RegValue>> {
        self.swap_in.as_ref().and_then(|s| s.borrow().clone())
    }

    /// Take over what another run left, before a change.
    fn absorb(&mut self) {
        if let Some(values) = self.swap_in.as_ref().and_then(|s| s.borrow_mut().take()) {
            self.values = values;
        }
    }
}

impl JournalStore for FakeRecord {
    fn read(&self, name: &str) -> Result<Option<RegValue>, JournalError> {
        if let Some(values) = self.swapped() {
            return Ok(values.get(name).cloned());
        }
        Ok(self.values.get(name).cloned())
    }

    fn write(&mut self, name: &str, value: &RegValue) -> Result<(), JournalError> {
        self.absorb();
        if self.fail_write == Some(name) {
            return Err(JournalError::Os {
                call: "RegSetValueExW",
                code: 5,
            });
        }
        self.writes += 1;
        self.values.insert(name.to_owned(), value.clone());
        Ok(())
    }

    fn delete(&mut self, name: &str) -> Result<(), JournalError> {
        self.absorb();
        self.values.remove(name);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), JournalError> {
        Ok(())
    }
}

impl RecordStore for FakeRecord {
    fn remove_key(&mut self) -> Result<(), JournalError> {
        self.absorb();
        if self.fail_remove_key {
            return Err(JournalError::Os {
                call: "RegDeleteTreeW",
                code: 5,
            });
        }
        self.values.clear();
        self.key_removed += 1;
        Ok(())
    }
}
