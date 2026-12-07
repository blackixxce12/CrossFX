//! The real lock and the real protected key, for an elevated CI runner only (package W4's
//! Windows leg): both change system state — a private namespace with a named mutex in it, a key
//! under `HKLM\SOFTWARE\CrossFX` — so they are ignored in the normal suite and never run on a
//! developer's or the owner's machine. Everything else of the crate is tested through fakes and
//! read-only calls.

#![cfg(windows)]

use std::process::Command;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use crossfx_core::fxvad::RegValue;
use crossfx_hardening::journal::{
    JournalStore, ProtectedKey, RECORD_ACCESS, WriteAhead, dacl_matches,
};
use crossfx_hardening::lock::{LockError, LockName, acquire_for_run};

/// A key of the tests' own beside the record, removed at the end.
const LIVE_KEY: &str = r"SOFTWARE\CrossFX\HardeningLiveTest";

/// The lock tests take turns. They are threads of one process, and Windows opens a private
/// namespace under one prefix once per process: a second open is `ERROR_DUP_NAME` (52; CI run
/// 47738486327). The helper takes its lock once per run, and each run is a process of its own.
static ONE_NAMESPACE: Mutex<()> = Mutex::new(());

/// Set for the process that plays the second run: how long it waits for the lock, in milliseconds.
const SECOND_RUN: &str = "CROSSFX_HARDENING_SECOND_RUN";

/// What a second run, a process of its own like every run of the helper, gets when it asks for the
/// lock and waits `millis` for it: this binary's lock test again, with [`SECOND_RUN`] set.
fn second_run(millis: u64) -> String {
    let output = Command::new(std::env::current_exe().expect("this test binary"))
        .args([
            "--ignored",
            "--exact",
            "the_lock_is_taken_once_and_refused_to_a_second_run_until_released",
            "--nocapture",
        ])
        .env(SECOND_RUN, millis.to_string())
        .output()
        .expect("the second run starts");
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout
        .lines()
        .find_map(|line| line.split_once("second run: "))
        .map_or_else(
            || panic!("the second run said nothing ({}): {stdout}", output.status),
            |(_, got)| got.to_owned(),
        )
}

#[test]
#[ignore = "creates a private namespace and a named mutex; needs an elevated token: CI's Windows runner only (W4)"]
fn the_lock_is_taken_once_and_refused_to_a_second_run_until_released() {
    if let Ok(millis) = std::env::var(SECOND_RUN) {
        let wait = Duration::from_millis(millis.parse().expect("milliseconds"));
        let got = acquire_for_run(LockName::FxvadTransaction, wait).map(|_| ());
        println!("second run: {got:?}");
        return;
    }
    let _turn = ONE_NAMESPACE.lock().unwrap_or_else(PoisonError::into_inner);
    let held = acquire_for_run(LockName::FxvadTransaction, Duration::from_secs(5)).expect("taken");
    assert!(!held.was_abandoned());
    // A second run finds the namespace, waits for the mutex and gives up.
    let busy: Result<(), LockError> = Err(LockError::Busy);
    assert_eq!(second_run(200), format!("{busy:?}"));
    drop(held);
    // Released, the next run takes it.
    let taken: Result<(), LockError> = Ok(());
    assert_eq!(second_run(5000), format!("{taken:?}"));
}

#[test]
#[ignore = "writes HKLM\\SOFTWARE\\CrossFX\\HardeningLiveTest; needs an elevated token: CI's Windows runner only (W4)"]
fn the_protected_key_is_created_read_back_and_written_ahead() {
    ProtectedKey::delete_key(LIVE_KEY).expect("clean start");
    let key = ProtectedKey::open(LIVE_KEY, RECORD_ACCESS).expect("created");
    assert!(key.created());
    assert_eq!(
        dacl_matches(RECORD_ACCESS, &key.dacl().expect("dacl")),
        Ok(())
    );
    let mut journal = WriteAhead::new(key);
    journal
        .step::<_, ()>(&[("State", RegValue::Sz("Installing".into()))], || Ok(()))
        .expect("step");
    journal
        .record(&[
            ("RecordVersion", RegValue::Dword(1)),
            ("FxvadOutcomeTime", RegValue::Qword(0x01DB_0000_0000_0000)),
            (
                "Packages",
                RegValue::MultiSz(vec!["oem5.inf;x;added=1;14.1.0.0".into()]),
            ),
        ])
        .expect("recorded");
    assert_eq!(
        journal.store().read("State"),
        Ok(Some(RegValue::Sz("Installing".into())))
    );
    drop(journal);
    // Opened again: not created, the same DACL.
    let again = ProtectedKey::open(LIVE_KEY, RECORD_ACCESS).expect("opened");
    assert!(!again.created());
    drop(again);
    ProtectedKey::delete_key(LIVE_KEY).expect("removed");
}

/// A token like an unelevated administrator's (the filtered token: Administrators deny-only, no
/// privileges, Medium integrity), as an impersonation token for one thread.
#[allow(unsafe_code)]
fn filtered_impersonation_token() -> windows::Win32::Foundation::HANDLE {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Security::{
        CreateRestrictedToken, CreateWellKnownSid, DISABLE_MAX_PRIVILEGE, DuplicateTokenEx, PSID,
        SECURITY_MAX_SID_SIZE, SID_AND_ATTRIBUTES, SecurityImpersonation, SetTokenInformation,
        TOKEN_ADJUST_DEFAULT, TOKEN_DUPLICATE, TOKEN_IMPERSONATE, TOKEN_MANDATORY_LABEL,
        TOKEN_QUERY, TokenImpersonation, TokenIntegrityLevel, WinBuiltinAdministratorsSid,
        WinMediumLabelSid,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// `SE_GROUP_INTEGRITY`.
    const GROUP_INTEGRITY: u32 = 0x20;
    let mut admins = [0_u8; SECURITY_MAX_SID_SIZE as usize];
    let mut medium = [0_u8; SECURITY_MAX_SID_SIZE as usize];
    for (kind, buffer) in [
        (WinBuiltinAdministratorsSid, &mut admins),
        (WinMediumLabelSid, &mut medium),
    ] {
        let mut size = u32::try_from(buffer.len()).unwrap_or(0);
        // SAFETY: a writable buffer of `size` bytes, the largest SID there is.
        unsafe {
            CreateWellKnownSid(
                kind,
                None,
                Some(PSID(buffer.as_mut_ptr().cast())),
                &raw mut size,
            )
        }
        .expect("a well-known SID");
    }
    let mut process = HANDLE::default();
    // SAFETY: this process's pseudo-handle; the token handle is ours (left to the process's end).
    unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_DUPLICATE | TOKEN_QUERY,
            &raw mut process,
        )
    }
    .expect("the process token");
    let disable = [SID_AND_ATTRIBUTES {
        Sid: PSID(admins.as_mut_ptr().cast()),
        Attributes: 0,
    }];
    let mut restricted = HANDLE::default();
    // SAFETY: the token and the SID outlive the call.
    unsafe {
        CreateRestrictedToken(
            process,
            DISABLE_MAX_PRIVILEGE,
            Some(&disable),
            None,
            None,
            &raw mut restricted,
        )
    }
    .expect("a filtered token");
    let mut impersonation = HANDLE::default();
    // SAFETY: as above.
    unsafe {
        DuplicateTokenEx(
            restricted,
            TOKEN_IMPERSONATE | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT,
            None,
            SecurityImpersonation,
            TokenImpersonation,
            &raw mut impersonation,
        )
    }
    .expect("an impersonation token");
    let label = TOKEN_MANDATORY_LABEL {
        Label: SID_AND_ATTRIBUTES {
            Sid: PSID(medium.as_mut_ptr().cast()),
            Attributes: GROUP_INTEGRITY,
        },
    };
    // SAFETY: the label and its SID outlive the call, which copies them.
    unsafe {
        SetTokenInformation(
            impersonation,
            TokenIntegrityLevel,
            (&raw const label).cast(),
            u32::try_from(size_of::<TOKEN_MANDATORY_LABEL>()).unwrap_or(0),
        )
    }
    .expect("Medium integrity");
    impersonation
}

#[test]
#[ignore = "creates a private namespace and a named mutex and impersonates a filtered token; needs an elevated token: CI's Windows runner only (W4)"]
#[allow(unsafe_code)]
fn an_unelevated_token_cannot_squat_the_namespace_or_its_mutex() {
    use crossfx_hardening::lock::{Created, LockOs, WindowsLocks};
    use windows::Win32::Security::RevertToSelf;
    use windows::Win32::System::Threading::SetThreadToken;

    let _turn = ONE_NAMESPACE.lock().unwrap_or_else(PoisonError::into_inner);
    let token = filtered_impersonation_token();
    // SAFETY: the raw handle value crosses to the squatter's thread, which only impersonates it.
    let raw = token.0 as usize;
    let squatter = std::thread::spawn(move || {
        let token = windows::Win32::Foundation::HANDLE(raw as *mut core::ffi::c_void);
        // SAFETY: this thread impersonates the filtered token until RevertToSelf below.
        unsafe { SetThreadToken(None, Some(token)) }.expect("impersonating");
        let mut locks = WindowsLocks;
        let created = locks.create_namespace();
        let opened = locks.open_namespace();
        // Whatever namespace it got, try to pre-create the mutex in it and keep it.
        let mutex = match (&created, &opened) {
            (Ok(Created::New(namespace)), _) | (_, Ok(namespace)) => locks
                .create_mutex(namespace, LockName::FxvadTransaction)
                .ok()
                .map(|_| "mutex"),
            _ => None,
        };
        let report = (
            created.as_ref().map(|c| matches!(c, Created::New(_))).ok(),
            opened.is_ok(),
            mutex,
        );
        // SAFETY: ends this thread's impersonation.
        unsafe { RevertToSelf() }.expect("reverted");
        report
    })
    .join()
    .expect("the squatter's thread");
    assert_eq!(
        squatter,
        (None, false, None),
        "a filtered (unelevated) token created or opened the Administrators-bounded namespace"
    );
    // And whatever it tried, an elevated run still takes the lock.
    let held = acquire_for_run(LockName::FxvadTransaction, Duration::from_secs(5)).expect("taken");
    drop(held);
}
