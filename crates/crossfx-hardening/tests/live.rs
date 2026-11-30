//! The real lock and the real protected key, for an elevated CI runner only (package W4's
//! Windows leg): both change system state — a private namespace with a named mutex in it, a key
//! under `HKLM\SOFTWARE\CrossFX` — so they are ignored in the normal suite and never run on a
//! developer's or the owner's machine. Everything else of the crate is tested through fakes and
//! read-only calls.

#![cfg(windows)]

use std::time::Duration;

use crossfx_core::fxvad::RegValue;
use crossfx_hardening::journal::{
    JournalStore, ProtectedKey, RECORD_ACCESS, WriteAhead, dacl_matches,
};
use crossfx_hardening::lock::{LockError, LockName, acquire_for_run};

/// A key of the tests' own beside the record, removed at the end.
const LIVE_KEY: &str = r"SOFTWARE\CrossFX\HardeningLiveTest";

#[test]
#[ignore = "creates a private namespace and a named mutex; needs an elevated token: CI's Windows runner only (W4)"]
fn the_lock_is_taken_once_and_refused_to_a_second_run_until_released() {
    let held = acquire_for_run(LockName::FxvadTransaction, Duration::from_secs(5)).expect("taken");
    assert!(!held.was_abandoned());
    // A second "run" on another thread (a mutex is owned per thread) waits and gives up.
    let second = std::thread::spawn(|| {
        acquire_for_run(LockName::FxvadTransaction, Duration::from_millis(200)).map(|_| ())
    })
    .join()
    .expect("thread");
    assert_eq!(second, Err(LockError::Busy));
    drop(held);
    let third = std::thread::spawn(|| {
        acquire_for_run(LockName::FxvadTransaction, Duration::from_secs(5)).map(|_| ())
    })
    .join()
    .expect("thread");
    assert_eq!(third, Ok(()));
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
