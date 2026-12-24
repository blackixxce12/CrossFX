//! The entry points Windows Installer calls, and the few system calls they make.
//!
//! A custom action runs inside Windows Installer's own custom action server with the
//! installation's handle. Nothing here may stop the installation: every failure is logged into the
//! installation log and every entry returns `ERROR_SUCCESS`. Nothing here panics (the release
//! profile aborts on a panic, which would end the custom action server): no `unwrap`, no indexing.

use std::os::windows::io::AsRawHandle as _;
use std::os::windows::process::CommandExt as _;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use windows::Win32::Foundation::{
    ERROR_MORE_DATA, ERROR_SUCCESS, FreeLibrary, HANDLE, HMODULE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW};
use windows::Win32::System::ApplicationInstallationAndServicing::{
    INSTALLMESSAGE_INFO, INSTALLSTATE, INSTALLSTATE_ABSENT, INSTALLSTATE_LOCAL,
    INSTALLSTATE_UNKNOWN, MSIHANDLE, MSIRUNMODE_REBOOTATEND, MsiCloseHandle, MsiCreateRecord,
    MsiGetFeatureStateW, MsiGetPropertyW, MsiProcessMessage, MsiRecordSetStringW,
    MsiSetFeatureStateW, MsiSetMode, MsiSetPropertyW,
};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GetModuleHandleExW,
};
use windows::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, REG_ROUTINE_FLAGS, RRF_RT_REG_DWORD, RRF_RT_REG_QWORD,
    RRF_SUBKEY_WOW6464KEY, RegGetValueW,
};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows_core::{GUID, PCWSTR, PWSTR};

use crossfx_apo_setup::OFFER_LIMIT;
use crossfx_apo_setup::offer::{Offer, apo_offer_here};
use crossfx_core::apo::{APO_DLL_NAME, APO_SETUP_EXE, APO_STATE_KEY};
use crossfx_core::fxvad::{self, RegValue};
use crossfx_hardening::journal;

use crate::apo_item::{
    APO_FEATURE, Choice, Page, command_line_choice, feature_wanted, offer_note, open_page,
    page_choice, refusal_text, step,
};
use crate::{
    APO_ASKED_PROPERTY, APO_CHOICE_PROPERTY, APO_EXIT_PENDING_REMOVAL, APO_OFFERED_PROPERTY,
    APO_PENDING_REMOVAL, APO_RUN_ID_PROPERTY, APO_RUN_START_PROPERTY, APO_SAID_PROPERTY,
    APO_SHOWN_PROPERTY, APO_STEP_PROPERTY, APO_SWITCH_PROPERTY, APO_TEXT_PROPERTY,
    APO_TICKED_PROPERTY, APO_TOUCHED_PROPERTY, CUSTOM_ACTION_DATA, DECLINED_HANDLED_PROPERTY,
    RUN_ID_PROPERTY, RUN_START_PROPERTY, braced_guid, is_set_aside, parse_run_start,
    remove_or_set_aside, restart_for_the_apo,
};

/// The package's feature of FxSound LLC's driver, in a build that carries it.
const DRIVER_FEATURE: &str = "FxvadDriver";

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
    let outcome = read_dword(fxvad::INSTALL_KEY, fxvad::FXVAD_OUTCOME);
    let time = read_qword(fxvad::INSTALL_KEY, fxvad::FXVAD_OUTCOME_TIME);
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
    let outcome = read_dword(fxvad::INSTALL_KEY, fxvad::FXVAD_OUTCOME);
    let time = read_qword(fxvad::INSTALL_KEY, fxvad::FXVAD_OUTCOME_TIME);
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

/// Records that the driver feature was offered and left out: sets `FxvadDeclined = 1`
/// ([`fxvad::FXVAD_DECLINED`]) under `HKLM\SOFTWARE\CrossFX` in the 64-bit view. DEFERRED, as
/// LocalSystem (`Impersonate="no"`): the only way to write `HKLM` from a custom action. The
/// package schedules it only when the feature is absent and could have been offered; a chosen
/// feature is installed by the helper, which clears the marker on success. Returns
/// `ERROR_SUCCESS` always.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn FxvadDeclineNote(install: MSIHANDLE) -> u32 {
    match journal::set_machine_value(
        fxvad::INSTALL_KEY,
        fxvad::FXVAD_DECLINED,
        &RegValue::Dword(1),
    ) {
        Ok(()) if read_dword(fxvad::INSTALL_KEY, fxvad::FXVAD_DECLINED) == Some(1) => log(
            install,
            "FxvadDeclineNote: the driver feature was left out; FxvadDeclined = 1 is recorded",
        ),
        Ok(()) => log(
            install,
            "FxvadDeclineNote: the declined marker did not read back as 1",
        ),
        Err(error) => log(
            install,
            &format!("FxvadDeclineNote: the declined marker could not be recorded: {error}"),
        ),
    }
    DONE
}

/// Whether an `ADDLOCAL` value explicitly asks for the driver feature: any token naming
/// `FxvadDriver` or `ALL` (case-insensitive, comma or semicolon separated).
fn explicitly_requests_driver(addlocal: Option<&str>) -> bool {
    addlocal.is_some_and(|value| {
        value.split([',', ';']).map(str::trim).any(|token| {
            token.eq_ignore_ascii_case("ALL") || token.eq_ignore_ascii_case(DRIVER_FEATURE)
        })
    })
}

/// An upgrade after the user removed or declined the driver: MigrateFeatureStates runs after
/// CostFinalize's Level conditions and can restore the old product's installed feature, so this
/// immediate action follows it in both sequences and turns `FxvadDriver` absent again when
/// `FxvadDeclined = 1` is in the 64-bit HKLM view and the command line did not request the
/// feature explicitly (`ADDLOCAL` naming `FxvadDriver` or `ALL`). It sets
/// `FXVADDECLINEDHANDLED = 1` so the execute sequence does not undo a choice made later on the
/// wizard's feature page. Returns `ERROR_SUCCESS` always.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn FxvadDeclinedState(install: MSIHANDLE) -> u32 {
    if read_dword(fxvad::INSTALL_KEY, fxvad::FXVAD_DECLINED) != Some(1) {
        log(
            install,
            "FxvadDeclinedState: no declined marker; the feature state is left to migration",
        );
        return DONE;
    }
    let addlocal = get_property(install, "ADDLOCAL");
    if explicitly_requests_driver(addlocal.as_deref()) {
        log(
            install,
            &format!(
                "FxvadDeclinedState: ADDLOCAL={:?} explicitly asks for the driver; the feature stays as requested",
                addlocal.as_deref().unwrap_or_default()
            ),
        );
    } else {
        let status = set_feature_state(install, DRIVER_FEATURE, INSTALLSTATE_ABSENT);
        if status == DONE {
            log(
                install,
                "FxvadDeclinedState: the declined driver feature is turned absent after feature migration",
            );
        } else {
            log(
                install,
                &format!(
                    "FxvadDeclinedState: MsiSetFeatureState(FxvadDriver, ABSENT) returned {status}"
                ),
            );
        }
    }
    if !set_property(install, DECLINED_HANDLED_PROPERTY, "1") {
        log(
            install,
            &format!(
                "FxvadDeclinedState: {DECLINED_HANDLED_PROPERTY} could not be set; the execute sequence may repeat the check"
            ),
        );
    }
    DONE
}

/// Keeps what the command line said of the APO's item as `APOCHOICE`, "auto" where it said nothing.
///
/// Scheduled in `InstallUISequence` only, before the wizard: when that ends, Windows Installer adds
/// the features chosen there to `ADDLOCAL` and `REMOVE`, and the installation could not tell them
/// from the user's own. Returns `ERROR_SUCCESS` always.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn ApoCommandLine(install: MSIHANDLE) -> u32 {
    let choice = said_choice(install);
    set_logged(
        install,
        "ApoCommandLine",
        APO_CHOICE_PROPERTY,
        choice.word(),
    );
    DONE
}

/// Fills in the wizard's page of the APO: whether the item is offered, the line below the box and
/// the box itself ([`open_page`]), from the APO helper's answer about this computer. Run by the
/// button that opens the page, each time, as the driver's feature may have changed since. Changes
/// nothing but the page's properties, which is also how it says anything in the log
/// ([`APO_SAID_PROPERTY`]). Returns `ERROR_SUCCESS` always.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn ApoOffer(install: MSIHANDLE) -> u32 {
    let offer = ask_offer(install, "ApoOffer");
    let installed = is_set(install, "Installed");
    let (driver_now, driver_then) = feature_state(install, DRIVER_FEATURE);
    let driver_chosen = driver_then == INSTALLSTATE_LOCAL;
    let driver_plays =
        driver_chosen || (driver_now == INSTALLSTATE_LOCAL && driver_then != INSTALLSTATE_ABSENT);
    let page = open_page(
        read_page(install),
        said_choice(install),
        offer.as_ref(),
        driver_plays,
    );
    let offered = offer.as_ref().is_some_and(|offer| offer.refusal.is_none());
    let text = match &offer {
        Some(offer) if offered => offer_note(offer, installed, driver_chosen).to_owned(),
        Some(offer) => refusal_text(offer.refusal),
        None => refusal_text(None),
    };
    for (name, value) in [
        (APO_OFFERED_PROPERTY, offered),
        (APO_TICKED_PROPERTY, page.ticked),
        (APO_SHOWN_PROPERTY, page.shown),
        (APO_TOUCHED_PROPERTY, page.touched),
        (APO_ASKED_PROPERTY, page.asked),
    ] {
        set_logged(install, "ApoOffer", name, if value { "1" } else { "" });
    }
    set_logged(install, "ApoOffer", APO_TEXT_PROPERTY, &text);
    DONE
}

/// Takes the page's answer as `APOCHOICE` ([`page_choice`]), when the user goes on from it.
/// Returns `ERROR_SUCCESS` always.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn ApoAnswer(install: MSIHANDLE) -> u32 {
    let choice = page_choice(read_page(install), is_set(install, APO_OFFERED_PROPERTY));
    set_logged(install, "ApoAnswer", APO_CHOICE_PROPERTY, choice.word());
    DONE
}

/// Makes the APO's step of this run (`ApoStep`) and the helper's switch (`ApoSwitch`) of what the
/// wizard or the command line said, and has the feature record it ([`feature_wanted`]). Where the
/// item is asked for on a computer the helper refuses, the feature is left out and the choice
/// dropped; the installation goes on.
///
/// Scheduled in `InstallExecuteSequence` after `MigrateFeatureStates`, so before `InstallValidate`,
/// the last place a feature's state can change. The computer is asked only when the item was asked
/// for: a run that says nothing does what 1.2.2 did. Returns `ERROR_SUCCESS` always.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn ApoDecide(install: MSIHANDLE) -> u32 {
    let mut choice = said_choice(install);
    let (now, then) = feature_state(install, APO_FEATURE);
    let is_there = now == INSTALLSTATE_LOCAL;
    let stays = then == INSTALLSTATE_LOCAL || (is_there && then != INSTALLSTATE_ABSENT);
    let refusal = if choice == Choice::On || (then == INSTALLSTATE_LOCAL && !is_there) {
        ask_offer(install, "ApoDecide").and_then(|offer| offer.refusal)
    } else {
        None
    };
    let state = match feature_wanted(choice, refusal.is_some()) {
        Some(true) if !stays => Some(INSTALLSTATE_LOCAL),
        Some(false) if stays => Some(INSTALLSTATE_ABSENT),
        _ => None,
    };
    if let Some(state) = state {
        let status = set_feature_state(install, APO_FEATURE, state);
        log(
            install,
            &format!(
                "ApoDecide: MsiSetFeatureState({APO_FEATURE}, {}) returned {status}",
                state.0
            ),
        );
    }
    if let Some(refusal) = refusal {
        log(
            install,
            &format!("ApoDecide: this computer cannot have the APO ({refusal}); it is left out"),
        );
        if choice == Choice::On {
            choice = Choice::Keep;
        }
    }
    let step = step(choice, get_property(install, "REMOVE").as_deref());
    set_logged(install, "ApoDecide", APO_STEP_PROPERTY, step.word());
    set_logged(install, "ApoDecide", APO_SWITCH_PROPERTY, choice.switch());
    DONE
}

/// What was said of the APO's item: `APOCHOICE`, or, before the wizard and in an installation
/// without one, the command line's `ADDLOCAL` and `REMOVE`.
fn said_choice(install: MSIHANDLE) -> Choice {
    get_property(install, APO_CHOICE_PROPERTY)
        .and_then(|word| Choice::from_word(&word))
        .unwrap_or_else(|| {
            command_line_choice(
                get_property(install, "ADDLOCAL").as_deref(),
                get_property(install, "REMOVE").as_deref(),
            )
        })
        .in_run(is_set(install, "Installed"))
}

/// The APO helper's answer about this computer, logged; `None` when it could not be found out, or
/// not in the time the helper's own verb has for it: the wizard's button, or every other
/// installation of the computer, waits meanwhile.
fn ask_offer(install: MSIHANDLE, action: &str) -> Option<Offer> {
    let (offer, said) = match answer_within(OFFER_LIMIT, apo_offer_here) {
        Some(Ok(offer)) => {
            let said = offer.lines().join(", ");
            (Some(offer), said)
        }
        Some(Err(error)) => (None, format!("could not be checked: {error}")),
        None => (
            None,
            format!(
                "could not be checked: no answer within {} s",
                OFFER_LIMIT.as_secs()
            ),
        ),
    };
    set_logged(install, action, APO_SAID_PROPERTY, &said);
    offer
}

/// `ask`'s answer from a thread of its own, or `None` when that has not ended within `limit`. A
/// system call that does not return cannot be ended from outside: its thread stays behind, and this
/// DLL with it ([`ModuleHold`]), until Windows Installer's process ends.
fn answer_within<T: Send + 'static>(
    limit: Duration,
    ask: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let hold = ModuleHold::take()?;
    // Not `thread::spawn`, which panics where Windows has no thread to give.
    let thread = std::thread::Builder::new()
        .name("crossfx-msi-ask".to_owned())
        .spawn(ask)
        .ok()?;
    let limit = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX - 1);
    // The thread's end, not its answer, is waited for: until then it runs this DLL's code.
    // SAFETY: the handle is the live thread's, which `thread` owns.
    let ended = unsafe { WaitForSingleObject(HANDLE(thread.as_raw_handle()), limit) };
    if ended == WAIT_OBJECT_0 {
        thread.join().ok()
    } else {
        std::mem::forget(hold);
        None
    }
}

/// Keeps this DLL loaded: Windows Installer unloads it after each action, which must not take the
/// code away from a thread that still runs. Given back when dropped; forgotten, it stays for the
/// process's life. Not `GET_MODULE_HANDLE_EX_FLAG_PIN`, which has no way back: Windows Installer
/// could then never delete its temporary copy of the DLL, even where the answer came at once.
struct ModuleHold(HMODULE);

impl ModuleHold {
    fn take() -> Option<Self> {
        let mut module = HMODULE::default();
        let address = ModuleHold::take as fn() -> Option<Self> as usize;
        // SAFETY: with `FROM_ADDRESS` the name is read as an address, here one of this module's; an
        // out-pointer to a local.
        unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                PCWSTR(address as *const u16),
                &raw mut module,
            )
        }
        .ok()?;
        Some(Self(module))
    }
}

impl Drop for ModuleHold {
    fn drop(&mut self) {
        // SAFETY: gives back the one reference `take` got. Windows Installer's own keeps the DLL
        // loaded while the entry point that asked runs.
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

fn read_page(install: MSIHANDLE) -> Page {
    Page {
        asked: is_set(install, APO_ASKED_PROPERTY),
        ticked: is_set(install, APO_TICKED_PROPERTY),
        shown: is_set(install, APO_SHOWN_PROPERTY),
        touched: is_set(install, APO_TOUCHED_PROPERTY),
    }
}

/// Sets `APORUNID` to a new GUID and `APORUNSTART` to the current UTC FILETIME. Scheduled before
/// `InstallInitialize` on every x64 install/repair (not on ARM64, where no APO action runs).
/// `APORUNSTART` is passed to the deferred `ApoRegister` action as `--run-start`; the helper
/// itself reads `FxvadOutcome`/`FxvadOutcomeTime` after the deferred driver step (SEC-A1).
/// Returns `ERROR_SUCCESS` always.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn ApoRunInit(install: MSIHANDLE) -> u32 {
    match GUID::new() {
        Ok(guid) => {
            let id = braced_guid(guid.data1, guid.data2, guid.data3, guid.data4);
            if set_property(install, APO_RUN_ID_PROPERTY, &id) {
                log(
                    install,
                    &format!("ApoRunInit: {APO_RUN_ID_PROPERTY} = {id}"),
                );
            } else {
                log(
                    install,
                    &format!("ApoRunInit: {APO_RUN_ID_PROPERTY} could not be set"),
                );
            }
        }
        Err(error) => log(
            install,
            &format!("ApoRunInit: no GUID ({error}); the helper makes its own record id"),
        ),
    }
    let start = now();
    if set_property(install, APO_RUN_START_PROPERTY, &start.to_string()) {
        log(
            install,
            &format!("ApoRunInit: {APO_RUN_START_PROPERTY} = {start}"),
        );
    } else {
        log(
            install,
            &format!("ApoRunInit: {APO_RUN_START_PROPERTY} could not be set"),
        );
    }
    DONE
}

/// Runs the APO helper's `unhook --restart-audio` as a deferred action and then removes the
/// APO's files only when the helper returned 0 (changed) or 2 (nothing to do), i.e. phase 2 of
/// the removal actually finished: the final `crossfx_apo.dll`, the staged `.new`, the previous
/// `.old` and `crossfx-apo-setup.exe`. Exit 3 means pending removal (phase 1 cleared the endpoint
/// lists; COM, context keys and journal wait for a Windows restart, and the helper's scheduled
/// finalizer will finish and remove the files after the restart): the files stay in place and
/// loadable and the log says so. On any other helper outcome the files also stay loadable; the
/// install still succeeds (`Return="ignore"`). A file still mapped (in audiodg) is renamed and
/// queued for deletion at the next restart under that name ([`remove_or_set_aside`]) with
/// `MoveFileExW(MOVEFILE_DELAY_UNTIL_REBOOT)`.
/// The command line comes in `CustomActionData` (the package's `ApoUnhook` property).
/// Returns `ERROR_SUCCESS` always.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn ApoUnhook(install: MSIHANDLE) -> u32 {
    let Some(command) = get_property(install, CUSTOM_ACTION_DATA) else {
        log(
            install,
            "ApoUnhook: no command in CustomActionData; the APO files stay",
        );
        return DONE;
    };
    let Some((program, args)) = split_command_line(&command) else {
        log(
            install,
            "ApoUnhook: the helper command line is malformed; the APO files stay",
        );
        return DONE;
    };
    log(install, &format!("ApoUnhook: {program} {}", args.join(" ")));
    let output = match Command::new(&program)
        .args(&args)
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output()
    {
        Ok(output) => output,
        Err(error) => {
            log(
                install,
                &format!("ApoUnhook: the APO helper did not start ({error}); the APO files stay"),
            );
            return DONE;
        }
    };
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        log(install, &format!("ApoUnhook helper: {line}"));
    }
    for line in String::from_utf8_lossy(&output.stderr).lines() {
        log(install, &format!("ApoUnhook helper: {line}"));
    }
    let code = output.status.code();
    log(
        install,
        &format!("ApoUnhook: the APO helper exited with {code:?}"),
    );
    if code == Some(i32::try_from(APO_EXIT_PENDING_REMOVAL).unwrap_or(3)) {
        // Not a silent success: ApoRestartCheck asks for the restart, which a deferred action
        // may not. The helper and DLL stay loadable until then.
        log(
            install,
            "ApoUnhook: removal finishes after Windows restart (pending removal); the APO files stay loadable and the scheduled finalizer removes them after the restart",
        );
        return DONE;
    }
    if !matches!(code, Some(0 | 2)) {
        log(
            install,
            "ApoUnhook: unhook did not finish; the APO files stay loadable",
        );
        return DONE;
    }
    let Some(folder) = Path::new(&program).parent() else {
        log(install, "ApoUnhook: no install folder for the APO files");
        return DONE;
    };
    for name in [
        APO_DLL_NAME,
        "crossfx_apo.dll.new",
        "crossfx_apo.dll.old",
        "crossfx_apo.dll.old.prev",
        APO_SETUP_EXE,
    ] {
        let path = folder.join(name);
        if !path.exists() {
            continue;
        }
        let done = remove_or_set_aside(
            &path,
            |path| std::fs::remove_file(path),
            |from, to| std::fs::rename(from, to),
            delete_at_restart,
        );
        log(install, &format!("ApoUnhook: {name} {done}"));
    }
    DONE
}

/// Asks for a restart at the end of the uninstall (msiexec ends with 3010) when the APO's removal
/// waits for one: the helper left `PendingRemoval` = 1 in its state key, or `ApoUnhook` set a file
/// in use aside ([`is_set_aside`]). The setup program's uninstaller has the same rule
/// (`ApoUninstallStep` and `RemoveApoFile` in crossfx.iss).
///
/// Scheduled in `InstallExecuteSequence` after `InstallFinalize`, where the deferred `ApoUnhook`
/// has run; that action cannot ask itself, as Windows Installer lets a deferred one only read
/// the run modes. Reads one value and the names in the folder, and writes nothing. Returns
/// `ERROR_SUCCESS` always.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn ApoRestartCheck(install: MSIHANDLE) -> u32 {
    let pending = read_dword(APO_STATE_KEY, APO_PENDING_REMOVAL);
    let set_aside = get_property(install, "INSTALLFOLDER")
        .and_then(|folder| std::fs::read_dir(folder).ok())
        .is_some_and(|files| {
            files
                .flatten()
                .any(|file| is_set_aside(&file.file_name().to_string_lossy()))
        });
    if restart_for_the_apo(pending, set_aside) {
        // SAFETY: the installation's own handle; a run mode Windows Installer lets an immediate
        // custom action set.
        let status = unsafe { MsiSetMode(install, MSIRUNMODE_REBOOTATEND, true) };
        log(
            install,
            &format!(
                "ApoRestartCheck: the removal finishes after a restart; MsiSetMode(REBOOTATEND) returned {status}"
            ),
        );
    } else {
        log(
            install,
            &format!(
                "ApoRestartCheck: no restart for the APO ({APO_PENDING_REMOVAL} {pending:?}, no file set aside)"
            ),
        );
    }
    DONE
}

/// Queues `path` for deletion at the next Windows start.
fn delete_at_restart(path: &Path) -> std::io::Result<()> {
    let existing = wide(&path.to_string_lossy());
    // SAFETY: a NUL-terminated path and a null destination; MoveFileExW only reads them.
    unsafe {
        MoveFileExW(
            PCWSTR(existing.as_ptr()),
            PCWSTR::null(),
            MOVEFILE_DELAY_UNTIL_REBOOT,
        )
    }
    .map_err(std::io::Error::from)
}

/// Splits a command line into the program and its arguments, with double quotes as the only
/// quoting (the package's `[INSTALLFOLDER]crossfx-apo-setup.exe unhook --restart-audio`).
fn split_command_line(line: &str) -> Option<(String, Vec<String>)> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut started = false;
    for ch in line.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                started = true;
            }
            c if c.is_whitespace() && !in_quotes => {
                if started {
                    tokens.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            c => {
                current.push(c);
                started = true;
            }
        }
    }
    if in_quotes {
        return None;
    }
    if started {
        tokens.push(current);
    }
    let mut iter = tokens.into_iter();
    let program = iter.next()?;
    Some((program, iter.collect()))
}

/// A string as Windows wants it: UTF-16, NUL-terminated.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The feature's state now and after this run, `INSTALLSTATE_UNKNOWN` for a feature this package
/// does not have.
fn feature_state(install: MSIHANDLE, feature: &str) -> (INSTALLSTATE, INSTALLSTATE) {
    let feature = wide(feature);
    let mut now = INSTALLSTATE_UNKNOWN;
    let mut then = INSTALLSTATE_UNKNOWN;
    // SAFETY: the installation's handle, a NUL-terminated name and two states that outlive the
    // call.
    let status = unsafe {
        MsiGetFeatureStateW(
            install,
            PCWSTR(feature.as_ptr()),
            &raw mut now,
            &raw mut then,
        )
    };
    if status == DONE {
        (now, then)
    } else {
        (INSTALLSTATE_UNKNOWN, INSTALLSTATE_UNKNOWN)
    }
}

/// Has this run bring the feature into `state`; Windows Installer's own status.
fn set_feature_state(install: MSIHANDLE, feature: &str, state: INSTALLSTATE) -> u32 {
    let feature = wide(feature);
    // SAFETY: the installation's handle and a NUL-terminated feature name that outlives the call.
    unsafe { MsiSetFeatureStateW(install, PCWSTR(feature.as_ptr()), state) }
}

/// Whether the property has a value.
fn is_set(install: MSIHANDLE, name: &str) -> bool {
    get_property(install, name).is_some()
}

fn set_logged(install: MSIHANDLE, action: &str, name: &str, value: &str) {
    let done = if set_property(install, name, value) {
        format!("{action}: {name} = {value}")
    } else {
        format!("{action}: {name} could not be set")
    };
    log(install, &done);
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
    // Room for a FILETIME in decimal; a longer value (ERROR_MORE_DATA) names the size needed in
    // characters, so grow once and read it again (ApoUnhook's command line is longer than 64).
    let mut buffer = vec![0_u16; 64];
    loop {
        let mut length = u32::try_from(buffer.len()).ok()?;
        // SAFETY: a NUL-terminated name and a buffer of the length given, which the call does not
        // overrun; on return `length` holds the characters written, without the terminator, or
        // the required size with the terminator on ERROR_MORE_DATA.
        let status = unsafe {
            MsiGetPropertyW(
                install,
                PCWSTR(name.as_ptr()),
                Some(PWSTR(buffer.as_mut_ptr())),
                Some(&raw mut length),
            )
        };
        if status == ERROR_MORE_DATA.0 {
            let needed = usize::try_from(length).ok()?.checked_add(1)?;
            if needed <= buffer.len() {
                return None;
            }
            buffer.resize(needed, 0);
            continue;
        }
        if status != DONE {
            return None;
        }
        let written = usize::try_from(length).ok()?;
        return buffer
            .get(..written)
            .map(String::from_utf16_lossy)
            .filter(|value| !value.is_empty());
    }
}

/// A value under `key` in `HKLM` (64-bit view), `size` bytes of the type `flags` names.
fn read_value(
    key: &str,
    name: &str,
    flags: REG_ROUTINE_FLAGS,
    data: *mut core::ffi::c_void,
    size: u32,
) -> bool {
    let key = wide(key);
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

fn read_dword(key: &str, name: &str) -> Option<u32> {
    let mut value = 0_u32;
    read_value(key, name, RRF_RT_REG_DWORD, (&raw mut value).cast(), 4).then_some(value)
}

fn read_qword(key: &str, name: &str) -> Option<u64> {
    let mut value = 0_u64;
    read_value(key, name, RRF_RT_REG_QWORD, (&raw mut value).cast(), 8).then_some(value)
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

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{answer_within, explicitly_requests_driver};

    #[test]
    fn a_question_that_does_not_come_back_is_given_up() {
        assert_eq!(answer_within(Duration::from_secs(60), || 7), Some(7));
        let asked = Instant::now();
        let never = answer_within(Duration::from_millis(50), || {
            std::thread::sleep(Duration::from_secs(30));
            7
        });
        assert_eq!(never, None);
        assert!(asked.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn this_computer_is_asked_with_the_helpers_limit() {
        let source = include_str!("msi.rs");
        let product = source.split("#[cfg(test)]").next().unwrap_or_default();
        assert!(product.contains("answer_within(OFFER_LIMIT, apo_offer_here)"));
        assert!(!product.contains("apo_offer_here()"));
    }

    #[test]
    fn only_an_addlocal_token_naming_the_driver_or_all_is_an_explicit_request() {
        assert!(!explicitly_requests_driver(None));
        assert!(!explicitly_requests_driver(Some("")));
        assert!(!explicitly_requests_driver(Some("CrossFX")));
        assert!(explicitly_requests_driver(Some("ALL")));
        assert!(explicitly_requests_driver(Some("CrossFX,FxvadDriver")));
        assert!(explicitly_requests_driver(Some("CrossFX; fxvaddriver")));
        assert!(!explicitly_requests_driver(Some(
            "CrossFX,FxvadDriverExtra"
        )));
    }
}
