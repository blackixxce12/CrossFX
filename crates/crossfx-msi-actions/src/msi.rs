//! The three entry points Windows Installer calls, and the few system calls they make.
//!
//! A custom action runs inside Windows Installer's own custom action server with the
//! installation's handle. Nothing here may stop the installation: every failure is logged into the
//! installation log and every entry returns `ERROR_SUCCESS`. Nothing here panics (the release
//! profile aborts on a panic, which would end the custom action server): no `unwrap`, no indexing.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::ApplicationInstallationAndServicing::{
    INSTALLMESSAGE_INFO, MSIHANDLE, MSIRUNMODE_REBOOTATEND, MsiCloseHandle, MsiCreateRecord,
    MsiGetPropertyW, MsiProcessMessage, MsiRecordSetStringW, MsiSetMode, MsiSetPropertyW,
};
use windows::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, REG_ROUTINE_FLAGS, RRF_RT_REG_DWORD, RRF_RT_REG_QWORD,
    RRF_SUBKEY_WOW6464KEY, RegGetValueW,
};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows_core::{GUID, PCWSTR, PWSTR};

use crossfx_core::fxvad::{self, RegValue};
use crossfx_hardening::journal;

use crate::{
    CUSTOM_ACTION_DATA, RUN_ID_PROPERTY, RUN_START_PROPERTY, braced_guid, parse_run_start,
};

/// `ERROR_SUCCESS` as a custom action returns it.
const DONE: u32 = ERROR_SUCCESS.0;

/// Sets `FXVADRUNID` to a new GUID and `FXVADRUNSTART` to the current UTC FILETIME.
///
/// Scheduled in `InstallExecuteSequence` before `InstallInitialize`, only when the run's
/// `FxvadInstall` will run. Returns `ERROR_SUCCESS` always; a property it could not set stays
/// empty, which the package's conditions take as "no run id" (logged).
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn FxvadRunInit(install: MSIHANDLE) -> u32 {
    match GUID::new() {
        Ok(guid) => {
            let id = braced_guid(guid.data1, guid.data2, guid.data3, guid.data4);
            if set_property(install, RUN_ID_PROPERTY, &id) {
                log(install, &format!("FxvadRunInit: {RUN_ID_PROPERTY} = {id}"));
            } else {
                log(
                    install,
                    &format!("FxvadRunInit: {RUN_ID_PROPERTY} could not be set"),
                );
            }
        }
        Err(error) => log(
            install,
            &format!(
                "FxvadRunInit: no GUID ({error}); the helper makes its own RecordId and the rollback action is not scheduled"
            ),
        ),
    }
    let start = now();
    if set_property(install, RUN_START_PROPERTY, &start.to_string()) {
        log(
            install,
            &format!("FxvadRunInit: {RUN_START_PROPERTY} = {start}"),
        );
    } else {
        log(
            install,
            &format!("FxvadRunInit: {RUN_START_PROPERTY} could not be set"),
        );
    }
    DONE
}

/// Asks for a restart at the end of the installation when this run's driver step ended with the
/// helper's exit 30 ([`fxvad::restart_after_run`] on `FxvadOutcome`, `FxvadOutcomeTime` and
/// `FXVADRUNSTART`).
///
/// Scheduled in `InstallExecuteSequence` after `InstallFinalize`, where the deferred
/// `FxvadInstall` has run. Reads two values under `HKLM\SOFTWARE\CrossFX` in the 64-bit view and
/// writes nothing. Returns `ERROR_SUCCESS` always.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn FxvadRestartCheck(install: MSIHANDLE) -> u32 {
    let Some(start) = get_property(install, RUN_START_PROPERTY).and_then(|v| parse_run_start(&v))
    else {
        log(
            install,
            &format!("FxvadRestartCheck: no {RUN_START_PROPERTY}; nothing to check"),
        );
        return DONE;
    };
    let outcome = read_dword(fxvad::FXVAD_OUTCOME);
    let time = read_qword(fxvad::FXVAD_OUTCOME_TIME);
    if fxvad::restart_after_run(outcome, time, start) {
        // SAFETY: the installation's own handle; a run mode Windows Installer lets a custom action
        // set.
        let status = unsafe { MsiSetMode(install, MSIRUNMODE_REBOOTATEND, true) };
        log(
            install,
            &format!(
                "FxvadRestartCheck: the driver step needs a restart (exit 30); MsiSetMode(REBOOTATEND) returned {status}"
            ),
        );
    } else {
        log(
            install,
            &format!(
                "FxvadRestartCheck: no restart for the driver (outcome {outcome:?}, time {time:?}, run start {start})"
            ),
        );
    }
    DONE
}

/// Records the failure of this run's driver step when the helper left no outcome for it (fix round
/// 2 of wave 3a, R2): [`fxvad::OUTCOME_INSTALLER_FAILED`] as `FxvadOutcome` and the current time
/// as `FxvadOutcomeTime` under `HKLM\SOFTWARE\CrossFX`.
///
/// The helper writes both at the end of every run that passes its place check. One that never
/// started (Smart App Control, security software) or was refused before that check writes none, and
/// `WixQuietExec` (`Return="ignore"`) says nothing of it, so CrossFX's first start would show
/// nothing of the failed step. DEFERRED, after `FxvadInstall`, as LocalSystem (`Impersonate="no"`):
/// the only way to write `HKLM` from a custom action. Its `CustomActionData` is `FXVADRUNSTART`,
/// this run's start; an outcome not older than it is the helper's own and is left as it is
/// ([`fxvad::run_wrote_outcome`]). Returns `ERROR_SUCCESS` always.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn FxvadOutcomeEnsure(install: MSIHANDLE) -> u32 {
    let Some(start) = get_property(install, CUSTOM_ACTION_DATA).and_then(|v| parse_run_start(&v))
    else {
        log(
            install,
            "FxvadOutcomeEnsure: no run start in CustomActionData; nothing to check",
        );
        return DONE;
    };
    let outcome = read_dword(fxvad::FXVAD_OUTCOME);
    let time = read_qword(fxvad::FXVAD_OUTCOME_TIME);
    if fxvad::run_wrote_outcome(outcome, time, start) {
        log(
            install,
            &format!("FxvadOutcomeEnsure: the helper recorded its outcome ({outcome:?})"),
        );
        return DONE;
    }
    // The helper's order and clock: the code, then the time, never older than the run's start.
    let end = now().max(start);
    let written = journal::set_machine_value(
        fxvad::INSTALL_KEY,
        fxvad::FXVAD_OUTCOME,
        &RegValue::Dword(fxvad::OUTCOME_INSTALLER_FAILED),
    )
    .and_then(|()| {
        journal::set_machine_value(
            fxvad::INSTALL_KEY,
            fxvad::FXVAD_OUTCOME_TIME,
            &RegValue::Qword(end),
        )
    });
    match written {
        Ok(()) => log(
            install,
            &format!(
                "FxvadOutcomeEnsure: the helper recorded no outcome for this run (found {outcome:?}, time {time:?}, run start {start}); {} recorded as the driver step's failure",
                fxvad::OUTCOME_INSTALLER_FAILED
            ),
        ),
        Err(error) => log(
            install,
            &format!("FxvadOutcomeEnsure: the failure could not be recorded: {error}"),
        ),
    }
    DONE
}

/// A string as Windows wants it: UTF-16, NUL-terminated.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn set_property(install: MSIHANDLE, name: &str, value: &str) -> bool {
    let name = wide(name);
    let value = wide(value);
    // SAFETY: the installation's handle and two NUL-terminated strings that outlive the call.
    let status = unsafe { MsiSetPropertyW(install, PCWSTR(name.as_ptr()), PCWSTR(value.as_ptr())) };
    status == DONE
}

fn get_property(install: MSIHANDLE, name: &str) -> Option<String> {
    let name = wide(name);
    // Room for a FILETIME in decimal, and more; a longer value (ERROR_MORE_DATA) is not one.
    let mut buffer = [0_u16; 64];
    let mut length = u32::try_from(buffer.len()).ok()?;
    // SAFETY: a NUL-terminated name and a buffer of the length given, which the call does not
    // overrun; on return `length` holds the characters written, without the terminator.
    let status = unsafe {
        MsiGetPropertyW(
            install,
            PCWSTR(name.as_ptr()),
            Some(PWSTR(buffer.as_mut_ptr())),
            Some(&raw mut length),
        )
    };
    if status != DONE {
        return None;
    }
    let written = usize::try_from(length).ok()?;
    buffer
        .get(..written)
        .map(String::from_utf16_lossy)
        .filter(|value| !value.is_empty())
}

/// A value under `HKLM\SOFTWARE\CrossFX` (64-bit view), `size` bytes of the type `flags` names.
fn read_value(
    name: &str,
    flags: REG_ROUTINE_FLAGS,
    data: *mut core::ffi::c_void,
    size: u32,
) -> bool {
    let key = wide(fxvad::INSTALL_KEY);
    let name = wide(name);
    let mut size = size;
    // SAFETY: NUL-terminated strings, and `data` points to `size` writable bytes (the callers'
    // `u32` and `u64`); RegGetValueW writes no more than that and fails on a value of another type.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            flags | RRF_SUBKEY_WOW6464KEY,
            None,
            Some(data),
            Some(&raw mut size),
        )
    };
    status == ERROR_SUCCESS
}

fn read_dword(name: &str) -> Option<u32> {
    let mut value = 0_u32;
    read_value(name, RRF_RT_REG_DWORD, (&raw mut value).cast(), 4).then_some(value)
}

fn read_qword(name: &str) -> Option<u64> {
    let mut value = 0_u64;
    read_value(name, RRF_RT_REG_QWORD, (&raw mut value).cast(), 8).then_some(value)
}

/// The current UTC time as a FILETIME, the clock and unit of the helper's `FxvadOutcomeTime`.
fn now() -> u64 {
    // SAFETY: a plain query.
    let time = unsafe { GetSystemTimeAsFileTime() };
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

/// One line into the installation log (`INSTALLMESSAGE_INFO`, field 0 the text).
fn log(install: MSIHANDLE, text: &str) {
    let text = wide(text);
    // SAFETY: a record of one field made and closed here; the text outlives the calls.
    unsafe {
        let record = MsiCreateRecord(1);
        if record.0 == 0 {
            return;
        }
        if MsiRecordSetStringW(record, 0, PCWSTR(text.as_ptr())) == DONE {
            MsiProcessMessage(install, INSTALLMESSAGE_INFO, record);
        }
        MsiCloseHandle(record);
    }
}
