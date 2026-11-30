//! The elevated helpers' single-run locks, in a private namespace bounded by
//! `BUILTIN\Administrators` (driver design rev 3 §3.2 item 7 (b), §4.7, K7, K15).
//!
//! Two runs of a helper must never interleave their steps: the setup's run and the uninstaller's,
//! two setups, the `.msi`'s LocalSystem run and an Inno one. A named mutex is the lock, and the
//! name must be one a standard user cannot take first — a `Global\` or session name can be created
//! and held by anyone, which would block every install (squatting). So the mutex lives in a
//! **private namespace** whose boundary descriptor holds the Administrators SID
//! (`CreateBoundaryDescriptorW` + `AddSIDToBoundaryDescriptor` + `CreatePrivateNamespaceW`):
//! Windows lets only a token in that group create or open it, so an unelevated process can neither
//! pre-create the namespace nor the mutex in it. The namespace and the mutex also get an explicit
//! DACL (SYSTEM and Administrators only, [`OBJECT_SDDL`]).
//!
//! These locks are separate from the lanes' `Global\CrossFX.Lane.<hash>` mutex (§4.7), which is
//! only a hand-over aid between users' sessions and lives in the engine.
//!
//! The rules ([`acquire`]) run on an [`LockOs`] — the real one ([`WindowsLocks`]) or a test's fake:
//! create the namespace, or open it when another administrator's run made it first (retrying a
//! few times when it vanished in between); create or open the mutex; wait for it within the time
//! the run has left. An abandoned mutex (a run that aborted) is taken, and reported, because the
//! journal (`journal`) lets the next run finish or undo what the aborted one left. A lock another
//! run still holds when the time is up is [`LockError::Busy`] (exit 13: "run this setup again").

use std::fmt;
use std::time::Duration;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND,
    ERROR_PATH_NOT_FOUND, GetLastError, HANDLE, HLOCAL, LocalFree, WAIT_ABANDONED, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    CreateWellKnownSid, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE,
    WinBuiltinAdministratorsSid,
};
use windows::Win32::System::Threading::{
    AddSIDToBoundaryDescriptor, ClosePrivateNamespace, CreateBoundaryDescriptorW, CreateMutexW,
    CreatePrivateNamespaceW, DeleteBoundaryDescriptor, OpenPrivateNamespaceW, ReleaseMutex,
    WaitForSingleObject,
};
use windows_core::PCWSTR;

use crate::wide;

/// The boundary descriptor's name, and the namespace's alias prefix.
pub const NAMESPACE: &str = "CrossFX.Helpers";

/// The DACL of the namespace and of every mutex in it: protected, SYSTEM and Administrators full
/// control, nobody else.
pub const OBJECT_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)";

/// How often [`acquire`] tries again when the namespace vanished between "it exists" and "open
/// it" (the run that made it closed it in between).
const NAMESPACE_ATTEMPTS: usize = 3;

/// A helper's single-run lock: one per journal, so that the driver helper and (from 1.2.0) the
/// APO helper and its task C each serialize their own writers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockName {
    /// `crossfx-driver-setup.exe`'s transaction: everything that writes the record
    /// `HKLM\SOFTWARE\CrossFX\Fxvad` and the devnode it describes.
    FxvadTransaction,
}

impl LockName {
    /// The mutex's name inside the namespace.
    #[must_use]
    pub const fn object_name(self) -> &'static str {
        match self {
            Self::FxvadTransaction => "Fxvad.Transaction",
        }
    }

    /// The full name Windows resolves: `<prefix>\<name>`.
    #[must_use]
    pub fn qualified(self) -> String {
        format!("{NAMESPACE}\\{}", self.object_name())
    }
}

/// Why the lock was not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockError {
    /// The token is not an administrator's: Windows refused the namespace (exit 10).
    NotAdministrator,
    /// Another run holds the lock, and the run's time is up (exit 13).
    Busy,
    /// A call failed otherwise (exit 10).
    Os {
        /// The call.
        call: &'static str,
        /// The Windows error code.
        code: u32,
    },
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAdministrator => {
                f.write_str("the administrators' namespace is refused to this token")
            }
            Self::Busy => f.write_str("another run of the helper holds the lock"),
            Self::Os { call, code } => write!(f, "{call} failed (Windows error {code})"),
        }
    }
}

impl std::error::Error for LockError {}

/// What creating the namespace gave.
#[derive(Debug)]
pub enum Created<N> {
    /// It is ours, new.
    New(N),
    /// It exists already (another administrator's run made it).
    Exists,
}

/// The outcome of a wait on the mutex.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// Owned.
    Acquired,
    /// Owned, but its last owner ended without releasing it.
    Abandoned,
    /// Not owned within the time.
    TimedOut,
    /// The wait failed: the Windows error code.
    Failed(u32),
}

/// The system calls [`acquire`] makes. `Namespace` and `Mutex` release what they hold when
/// dropped (a mutex this process owns is released first: [`Held`] keeps that order).
pub trait LockOs {
    /// An open private namespace.
    type Namespace;
    /// A mutex handle; owned once [`LockOs::wait`] said so.
    type Mutex;

    /// `CreatePrivateNamespaceW` with the Administrators boundary: an error code on failure.
    fn create_namespace(&mut self) -> Result<Created<Self::Namespace>, u32>;
    /// `OpenPrivateNamespaceW` with the same boundary.
    fn open_namespace(&mut self) -> Result<Self::Namespace, u32>;
    /// `CreateMutexW(<prefix>\<name>)`, not owned, with [`OBJECT_SDDL`]; opens it when it exists.
    fn create_mutex(
        &mut self,
        namespace: &Self::Namespace,
        name: LockName,
    ) -> Result<Self::Mutex, u32>;
    /// Wait for the mutex at most `timeout`; on [`Wait::Acquired`] or [`Wait::Abandoned`] the
    /// mutex is marked owned, so that dropping it releases it.
    fn wait(&mut self, mutex: &mut Self::Mutex, timeout: Duration) -> Wait;
}

/// A lock this run holds. Dropping it releases the mutex, then closes the namespace.
#[derive(Debug)]
pub struct Held<N, M> {
    // Field order is drop order: the mutex is released before its namespace is closed.
    mutex: M,
    namespace: N,
    abandoned: bool,
}

impl<N, M> Held<N, M> {
    /// Whether the previous owner ended without releasing it: a run aborted, and the journal says
    /// what it left.
    #[must_use]
    pub fn was_abandoned(&self) -> bool {
        self.abandoned
    }

    /// The namespace and the mutex, for a test to look at.
    pub fn parts(&self) -> (&N, &M) {
        (&self.namespace, &self.mutex)
    }
}

/// Map a namespace call's error: access denied is a token outside the boundary.
fn namespace_error(call: &'static str, code: u32) -> LockError {
    if code == ERROR_ACCESS_DENIED.0 {
        LockError::NotAdministrator
    } else {
        LockError::Os { call, code }
    }
}

/// Take `name`'s lock within `timeout` (the time the run has left): the rules of the module docs.
pub fn acquire<O: LockOs>(
    os: &mut O,
    name: LockName,
    timeout: Duration,
) -> Result<Held<O::Namespace, O::Mutex>, LockError> {
    let mut namespace = None;
    for _ in 0..NAMESPACE_ATTEMPTS {
        match os.create_namespace() {
            Ok(Created::New(created)) => {
                namespace = Some(created);
                break;
            }
            Ok(Created::Exists) => match os.open_namespace() {
                Ok(opened) => {
                    namespace = Some(opened);
                    break;
                }
                // Gone again between the two calls: its creator closed it. Create it anew.
                Err(code) if code == ERROR_FILE_NOT_FOUND.0 || code == ERROR_PATH_NOT_FOUND.0 => {}
                Err(code) => return Err(namespace_error("OpenPrivateNamespaceW", code)),
            },
            Err(code) => return Err(namespace_error("CreatePrivateNamespaceW", code)),
        }
    }
    let namespace = namespace.ok_or(LockError::Os {
        call: "OpenPrivateNamespaceW",
        code: ERROR_FILE_NOT_FOUND.0,
    })?;
    let mut mutex = os
        .create_mutex(&namespace, name)
        .map_err(|code| namespace_error("CreateMutexW", code))?;
    let abandoned = match os.wait(&mut mutex, timeout) {
        Wait::Acquired => false,
        Wait::Abandoned => true,
        Wait::TimedOut => return Err(LockError::Busy),
        Wait::Failed(code) => {
            return Err(LockError::Os {
                call: "WaitForSingleObject",
                code,
            });
        }
    };
    Ok(Held {
        mutex,
        namespace,
        abandoned,
    })
}

// ---- the real calls -------------------------------------------------------------------------

/// A security descriptor made from SDDL, freed when dropped.
struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    #[allow(unsafe_code)]
    fn from_sddl(sddl: &str) -> Result<Self, u32> {
        let text = wide(sddl);
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `text` is a NUL-terminated wide string that outlives the call; the descriptor is
        // allocated by the call and freed in `Drop`.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(text.as_ptr()),
                SDDL_REVISION_1,
                &raw mut descriptor,
                None,
            )
        }
        .map_err(|error| error.code().0.cast_unsigned() & 0xFFFF)?;
        Ok(Self(descriptor))
    }

    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(u32::MAX),
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: false.into(),
        }
    }
}

impl Drop for Descriptor {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: allocated with LocalAlloc by the SDDL conversion, freed once.
        unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
    }
}

/// The Administrators boundary descriptor, deleted when dropped.
struct Boundary(HANDLE);

impl Boundary {
    #[allow(unsafe_code)]
    fn new() -> Result<Self, u32> {
        let name = wide(NAMESPACE);
        // SAFETY: a NUL-terminated wide string that outlives the call.
        let handle = unsafe { CreateBoundaryDescriptorW(PCWSTR(name.as_ptr()), 0) };
        if handle.is_invalid() {
            // SAFETY: reads this thread's last error.
            return Err(unsafe { GetLastError() }.0);
        }
        let mut boundary = Self(handle);
        let mut sid = [0_u8; SECURITY_MAX_SID_SIZE as usize];
        let mut size = u32::try_from(sid.len()).unwrap_or(0);
        // SAFETY: `sid` is a writable buffer of `size` bytes, the largest SID there is.
        unsafe {
            CreateWellKnownSid(
                WinBuiltinAdministratorsSid,
                None,
                Some(PSID(sid.as_mut_ptr().cast())),
                &raw mut size,
            )
        }
        .map_err(|error| error.code().0.cast_unsigned() & 0xFFFF)?;
        // SAFETY: the descriptor handle is ours; the SID is valid for the call, which copies it.
        unsafe { AddSIDToBoundaryDescriptor(&raw mut boundary.0, PSID(sid.as_mut_ptr().cast())) }
            .map_err(|error| error.code().0.cast_unsigned() & 0xFFFF)?;
        Ok(boundary)
    }
}

impl Drop for Boundary {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: a boundary descriptor this value created, deleted once.
        unsafe { DeleteBoundaryDescriptor(self.0) };
    }
}

/// An open private namespace; closed (never destroyed: another run may use it) when dropped.
#[derive(Debug)]
pub struct Namespace(HANDLE);

impl Drop for Namespace {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: a namespace handle this value owns, closed once; flag 0 keeps the namespace for
        // whoever else has it open.
        unsafe { ClosePrivateNamespace(self.0, 0) };
    }
}

/// A mutex handle; released when owned, then closed, when dropped.
#[derive(Debug)]
pub struct Mutex {
    handle: HANDLE,
    owned: bool,
}

impl Drop for Mutex {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if self.owned {
            // SAFETY: this thread owns the mutex (the wait said so).
            let _ = unsafe { ReleaseMutex(self.handle) };
        }
        // SAFETY: a handle this value owns, closed once.
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

/// The real [`LockOs`].
#[derive(Debug, Default)]
pub struct WindowsLocks;

impl LockOs for WindowsLocks {
    type Namespace = Namespace;
    type Mutex = Mutex;

    #[allow(unsafe_code)]
    fn create_namespace(&mut self) -> Result<Created<Namespace>, u32> {
        let boundary = Boundary::new()?;
        let descriptor = Descriptor::from_sddl(OBJECT_SDDL)?;
        let attributes = descriptor.attributes();
        let prefix = wide(NAMESPACE);
        // SAFETY: the attributes, the boundary and the prefix outlive the call.
        let handle = unsafe {
            CreatePrivateNamespaceW(
                Some(&raw const attributes),
                boundary.0.0.cast_const(),
                PCWSTR(prefix.as_ptr()),
            )
        };
        if handle.is_invalid() {
            // SAFETY: reads this thread's last error.
            let code = unsafe { GetLastError() }.0;
            return if code == ERROR_ALREADY_EXISTS.0 {
                Ok(Created::Exists)
            } else {
                Err(code)
            };
        }
        Ok(Created::New(Namespace(handle)))
    }

    #[allow(unsafe_code)]
    fn open_namespace(&mut self) -> Result<Namespace, u32> {
        let boundary = Boundary::new()?;
        let prefix = wide(NAMESPACE);
        // SAFETY: the boundary and the prefix outlive the call.
        let handle =
            unsafe { OpenPrivateNamespaceW(boundary.0.0.cast_const(), PCWSTR(prefix.as_ptr())) };
        if handle.is_invalid() {
            // SAFETY: reads this thread's last error.
            return Err(unsafe { GetLastError() }.0);
        }
        Ok(Namespace(handle))
    }

    #[allow(unsafe_code)]
    fn create_mutex(&mut self, _namespace: &Namespace, name: LockName) -> Result<Mutex, u32> {
        let descriptor = Descriptor::from_sddl(OBJECT_SDDL)?;
        let attributes = descriptor.attributes();
        let qualified = wide(&name.qualified());
        // SAFETY: the attributes and the name outlive the call. The namespace stays open while the
        // name is resolved (the caller holds it).
        let handle = unsafe {
            CreateMutexW(
                Some(&raw const attributes),
                false,
                PCWSTR(qualified.as_ptr()),
            )
        }
        .map_err(|error| error.code().0.cast_unsigned() & 0xFFFF)?;
        Ok(Mutex {
            handle,
            owned: false,
        })
    }

    #[allow(unsafe_code)]
    fn wait(&mut self, mutex: &mut Mutex, timeout: Duration) -> Wait {
        let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: a mutex handle this process holds.
        let event = unsafe { WaitForSingleObject(mutex.handle, millis) };
        if event == WAIT_OBJECT_0 {
            mutex.owned = true;
            Wait::Acquired
        } else if event == WAIT_ABANDONED {
            mutex.owned = true;
            Wait::Abandoned
        } else if event == WAIT_TIMEOUT {
            Wait::TimedOut
        } else {
            // SAFETY: reads this thread's last error.
            Wait::Failed(unsafe { GetLastError() }.0)
        }
    }
}

/// Take `name`'s lock for real, within `timeout`.
pub fn acquire_for_run(
    name: LockName,
    timeout: Duration,
) -> Result<Held<Namespace, Mutex>, LockError> {
    acquire(&mut WindowsLocks, name, timeout)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    /// What the fake did, in order.
    type Log = Rc<RefCell<Vec<String>>>;

    /// A fake namespace and mutex that log their release.
    #[derive(Debug)]
    struct FakeNamespace(Log);
    impl Drop for FakeNamespace {
        fn drop(&mut self) {
            self.0.borrow_mut().push("close namespace".into());
        }
    }

    #[derive(Debug)]
    struct FakeMutex {
        log: Log,
        owned: bool,
    }
    impl Drop for FakeMutex {
        fn drop(&mut self) {
            if self.owned {
                self.log.borrow_mut().push("release mutex".into());
            }
            self.log.borrow_mut().push("close mutex".into());
        }
    }

    /// The fake: scripted answers, popped in order.
    struct Fake {
        log: Log,
        create: Vec<Result<bool, u32>>,
        open: Vec<Result<(), u32>>,
        mutex: Result<(), u32>,
        wait: Wait,
        waited: Option<Duration>,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                log: Rc::default(),
                create: vec![Ok(true)],
                open: Vec::new(),
                mutex: Ok(()),
                wait: Wait::Acquired,
                waited: None,
            }
        }
    }

    impl LockOs for Fake {
        type Namespace = FakeNamespace;
        type Mutex = FakeMutex;

        fn create_namespace(&mut self) -> Result<Created<FakeNamespace>, u32> {
            self.log.borrow_mut().push("create namespace".into());
            match self.create.remove(0)? {
                true => Ok(Created::New(FakeNamespace(Rc::clone(&self.log)))),
                false => Ok(Created::Exists),
            }
        }

        fn open_namespace(&mut self) -> Result<FakeNamespace, u32> {
            self.log.borrow_mut().push("open namespace".into());
            self.open.remove(0)?;
            Ok(FakeNamespace(Rc::clone(&self.log)))
        }

        fn create_mutex(&mut self, _: &FakeNamespace, name: LockName) -> Result<FakeMutex, u32> {
            self.log
                .borrow_mut()
                .push(format!("create mutex {}", name.qualified()));
            self.mutex?;
            Ok(FakeMutex {
                log: Rc::clone(&self.log),
                owned: false,
            })
        }

        fn wait(&mut self, mutex: &mut FakeMutex, timeout: Duration) -> Wait {
            self.waited = Some(timeout);
            if matches!(self.wait, Wait::Acquired | Wait::Abandoned) {
                mutex.owned = true;
            }
            self.wait
        }
    }

    const NAME: LockName = LockName::FxvadTransaction;
    const LIMIT: Duration = Duration::from_secs(170);

    fn log(fake: &Fake) -> Vec<String> {
        fake.log.borrow().clone()
    }

    #[test]
    fn the_lock_is_in_the_private_namespace_not_a_global_name() {
        assert_eq!(NAME.qualified(), r"CrossFX.Helpers\Fxvad.Transaction");
        assert!(!NAME.qualified().starts_with("Global\\"));
        assert!(!NAME.qualified().starts_with("Local\\"));
        // The lanes' hand-over mutex is another object altogether (§4.7).
        assert!(!NAME.qualified().contains("Lane"));
        // Protected: nothing inherited; SYSTEM and Administrators only.
        assert!(OBJECT_SDDL.starts_with("D:P"));
        assert!(!OBJECT_SDDL.contains(";BU)") && !OBJECT_SDDL.contains(";WD)"));
        assert!(!OBJECT_SDDL.contains(";IU)") && !OBJECT_SDDL.contains(";AU)"));
    }

    #[test]
    fn a_first_run_creates_the_namespace_takes_the_mutex_and_releases_in_order() {
        let mut fake = Fake::new();
        let held = acquire(&mut fake, NAME, LIMIT).expect("taken");
        assert!(!held.was_abandoned());
        assert_eq!(fake.waited, Some(LIMIT));
        drop(held);
        assert_eq!(
            log(&fake),
            [
                "create namespace",
                r"create mutex CrossFX.Helpers\Fxvad.Transaction",
                "release mutex",
                "close mutex",
                "close namespace",
            ]
        );
    }

    #[test]
    fn a_namespace_another_administrators_run_made_is_opened() {
        let mut fake = Fake::new();
        fake.create = vec![Ok(false)];
        fake.open = vec![Ok(())];
        let held = acquire(&mut fake, NAME, LIMIT).expect("taken");
        drop(held);
        assert_eq!(log(&fake)[..2], ["create namespace", "open namespace"]);
    }

    #[test]
    fn a_namespace_that_vanished_in_between_is_created_anew() {
        let mut fake = Fake::new();
        fake.create = vec![Ok(false), Ok(true)];
        fake.open = vec![Err(ERROR_FILE_NOT_FOUND.0)];
        assert!(acquire(&mut fake, NAME, LIMIT).is_ok());
        assert_eq!(
            log(&fake)[..3],
            ["create namespace", "open namespace", "create namespace"]
        );
    }

    #[test]
    fn a_namespace_that_keeps_vanishing_is_given_up_after_three_tries() {
        let mut fake = Fake::new();
        fake.create = vec![Ok(false); 3];
        fake.open = vec![Err(ERROR_PATH_NOT_FOUND.0); 3];
        assert!(matches!(
            acquire(&mut fake, NAME, LIMIT),
            Err(LockError::Os { .. })
        ));
        assert_eq!(log(&fake).len(), 6);
    }

    #[test]
    fn an_unelevated_token_is_refused_the_namespace() {
        // A standard user's token is not in the boundary: Windows answers access denied, whether
        // creating or opening — so an unelevated squatter can make neither the namespace nor the
        // mutex, and the helper's own unelevated run is exit 10.
        let mut fake = Fake::new();
        fake.create = vec![Err(ERROR_ACCESS_DENIED.0)];
        let refused = acquire(&mut fake, NAME, LIMIT).expect_err("refused");
        assert_eq!(refused, LockError::NotAdministrator);
        assert_eq!(crate::Refusal::from(refused).exit_code(), 10);

        let mut fake = Fake::new();
        fake.create = vec![Ok(false)];
        fake.open = vec![Err(ERROR_ACCESS_DENIED.0)];
        assert_eq!(
            acquire(&mut fake, NAME, LIMIT).expect_err("refused"),
            LockError::NotAdministrator
        );
    }

    #[test]
    fn a_lock_held_by_another_run_past_the_time_is_busy_and_holds_nothing() {
        let mut fake = Fake::new();
        fake.wait = Wait::TimedOut;
        let busy = acquire(&mut fake, NAME, LIMIT).expect_err("busy");
        assert_eq!(busy, LockError::Busy);
        assert_eq!(crate::Refusal::from(busy).exit_code(), 13);
        // Nothing owned, so nothing released; both handles closed.
        let log = log(&fake);
        assert!(!log.iter().any(|line| line == "release mutex"));
        assert!(log.iter().any(|line| line == "close mutex"));
        assert!(log.iter().any(|line| line == "close namespace"));
    }

    #[test]
    fn an_abandoned_lock_is_taken_and_said() {
        let mut fake = Fake::new();
        fake.wait = Wait::Abandoned;
        let held = acquire(&mut fake, NAME, LIMIT).expect("taken");
        assert!(held.was_abandoned());
        drop(held);
        assert!(log(&fake).iter().any(|line| line == "release mutex"));
    }

    #[test]
    fn other_failures_are_errors_with_their_call() {
        let mut fake = Fake::new();
        fake.create = vec![Err(1450)];
        assert_eq!(
            acquire(&mut fake, NAME, LIMIT).expect_err("failed"),
            LockError::Os {
                call: "CreatePrivateNamespaceW",
                code: 1450
            }
        );
        let mut fake = Fake::new();
        fake.mutex = Err(6);
        assert_eq!(
            acquire(&mut fake, NAME, LIMIT).expect_err("failed"),
            LockError::Os {
                call: "CreateMutexW",
                code: 6
            }
        );
        let mut fake = Fake::new();
        fake.wait = Wait::Failed(6);
        assert_eq!(
            acquire(&mut fake, NAME, LIMIT).expect_err("failed"),
            LockError::Os {
                call: "WaitForSingleObject",
                code: 6
            }
        );
    }

    #[test]
    fn the_objects_descriptor_is_valid_sddl() {
        // In memory only: no object is created.
        assert!(Descriptor::from_sddl(OBJECT_SDDL).is_ok());
    }
}
