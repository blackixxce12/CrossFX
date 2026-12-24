//! `crossfx_msi_actions.dll`: the custom actions of CrossFX's `.msi` (APO design rev 4 R4-D43;
//! driver design rev 3 §3.5 item 5). Everything that changes the system is a helper's (the
//! driver's `crossfx-driver-setup.exe` or the APO's `crossfx-apo-setup.exe`), which the package's
//! deferred actions run through WiX's `WixQuietExec`; these only fill in what Windows Installer
//! itself cannot (and `ApoUnhook` runs the APO helper and removes its files after a finished
//! unhook, keeping them loadable on failure or pending removal):
//!
//! - [`FxvadRunInit`], before the installation script is written: `FXVADRUNID`, a GUID made for
//!   this run (Windows Installer has no property that differs from run to run), which the deferred
//!   `FxvadInstall` passes as `install --record-id` and the rollback action `FxvadInstallRollback`
//!   as `rollback --record-id`, so that a rollback undoes only what this run created; and
//!   `FXVADRUNSTART`, the run's start as a UTC FILETIME;
//! - [`FxvadRestartCheck`], after `InstallFinalize`: when this run's driver step ended with the
//!   helper's exit 30 ("installed, restart needed"), which it records as `FxvadOutcome` and
//!   `FxvadOutcomeTime` under `HKLM\SOFTWARE\CrossFX`, it asks Windows Installer for a restart at
//!   the end (`MSIRUNMODE_REBOOTATEND`, so msiexec ends with 3010). `WixQuietExec` cannot: it takes
//!   every non-zero exit code for a failure and never sets a run mode (open point 6);
//! - [`FxvadOutcomeEnsure`], DEFERRED, right after the deferred `FxvadInstall` and as LocalSystem:
//!   when the helper left no outcome for this run (it never started, or was refused before its
//!   place check, so that `WixQuietExec` could only say "failed", which `Return="ignore"` drops),
//!   it records the helper's own "failed, nothing left" (exit 20) as `FxvadOutcome`, so that
//!   CrossFX's first start shows `install_failed` for entry 3 instead of nothing (fix round 2 of
//!   wave 3a, R2). The write is `crossfx_hardening::journal::set_machine_value`, the one the helper
//!   writes its own outcome with;
//! - [`ApoRunInit`], before the installation script is written: `APORUNID` and `APORUNSTART` for
//!   the APO actions (the deferred `ApoRegister` passes `--run-start=[APORUNSTART]`, and the
//!   helper resolves this run's driver outcome from `HKLM\SOFTWARE\CrossFX` at deferred execution
//!   time, after `FxvadOutcomeEnsure`; never an immediate property computed before the deferred
//!   driver step, SEC-A1);
//! - [`ApoCommandLine`], [`ApoOffer`] and [`ApoAnswer`], in the wizard, and [`ApoDecide`], in the
//!   installation: the APO's item (`apo_item`). The first keeps what `ADDLOCAL` and `REMOVE` said
//!   of it, before the wizard's own choices are added to them; the second fills in the page with
//!   the APO helper's answer about this computer (`crossfx_apo_setup::offer`, linked in: no
//!   condition is repeated here or in the package); the third takes the user's answer; the last
//!   makes the helper's switch and the APO's step of them;
//! - [`ApoUnhook`], deferred: runs `crossfx-apo-setup.exe unhook --restart-audio`; removes the
//!   APO files only after exit 0 (changed) or 2 (nothing to do), i.e. phase 2 finished. Exit 3
//!   ([`APO_EXIT_PENDING_REMOVAL`]) is pending removal: the helper and DLL stay loadable and the
//!   helper's scheduled finalizer finishes and removes them after the next Windows start; the
//!   same for any other failure;
//! - [`ApoRestartCheck`], after `InstallFinalize` of an uninstall: asks for a restart at the end
//!   when the helper left a pending removal ([`APO_PENDING_REMOVAL`]), which the deferred
//!   `ApoUnhook` cannot (Windows Installer lets a deferred action set no run mode).
//!
//! `FxvadRunInit` and the two restart checks read and write nothing else than they say;
//! `FxvadOutcomeEnsure` writes only those two values and only in that case; `ApoRunInit` sets its
//! two properties, the item's four only read the computer and set properties and the feature's
//! state, and `ApoUnhook` invokes the helper and removes its files after a finished
//! unhook. None can fail the installation: each logs what it did and returns success whatever
//! happened (the package also schedules them with
//! `Return="ignore"`). Without `FXVADRUNID` the helper makes its own `RecordId` and the rollback
//! action is not scheduled; without the restart the helper's outcome still tells CrossFX's first
//! start that the driver waits for one.
//!
//! Windows only: on every other target this library is empty.

#![cfg_attr(not(windows), allow(rustdoc::broken_intra_doc_links))]
#![cfg(windows)]

use std::io;
use std::path::{Path, PathBuf};

use crossfx_core::apo::{APO_DLL_NAME, APO_SETUP_EXE};

mod apo_item;
mod msi;

pub use msi::{
    ApoAnswer, ApoCommandLine, ApoDecide, ApoOffer, ApoRestartCheck, ApoRunInit, ApoUnhook,
    FxvadDeclineNote, FxvadDeclinedState, FxvadOutcomeEnsure, FxvadRestartCheck, FxvadRunInit,
};

/// The property `FxvadDeclinedState` sets once it has handled (or kept) the declined feature in
/// the upgrade: the execute sequence then leaves a choice made on the wizard's feature page alone.
pub const DECLINED_HANDLED_PROPERTY: &str = "FXVADDECLINEDHANDLED";

/// The property `FxvadRunInit` sets to this run's GUID.
pub const RUN_ID_PROPERTY: &str = "FXVADRUNID";
/// The property `FxvadRunInit` sets to this run's start, a UTC FILETIME in decimal.
pub const RUN_START_PROPERTY: &str = "FXVADRUNSTART";
/// The property `ApoRunInit` sets to this run's GUID for the APO actions and their rollback.
pub const APO_RUN_ID_PROPERTY: &str = "APORUNID";
/// The property `ApoRunInit` sets to this run's start, a UTC FILETIME in decimal; the deferred
/// `ApoRegister` action passes it as `--run-start`, so the helper resolves this run's driver
/// outcome from `HKLM\SOFTWARE\CrossFX` at deferred execution time (never from an immediate
/// property computed before the deferred driver step, SEC-A1).
pub const APO_RUN_START_PROPERTY: &str = "APORUNSTART";
/// What was said of the APO's item (`apo_item::Choice`'s words), from the wizard to the
/// installation: a public property, or Windows Installer would not hand it over.
pub const APO_CHOICE_PROPERTY: &str = "APOCHOICE";
/// The APO's step in this run (`apo_item::Step`'s words), for the package's conditions.
pub const APO_STEP_PROPERTY: &str = "ApoStep";
/// The end of the helper's `register` line: `--apo=…` with a space before it, or nothing. Private,
/// so that no command line can set it.
pub const APO_SWITCH_PROPERTY: &str = "ApoSwitch";
/// The page's properties, all private, "1" or empty, but for the line below the box
/// ([`APO_TEXT_PROPERTY`]): whether the item is offered, the box, and what
/// `apo_item::Page` keeps.
pub const APO_OFFERED_PROPERTY: &str = "ApoOffered";
/// The helper's answer as it came, for the installation log alone, where Windows Installer writes
/// every property an action sets: an action a dialog's button runs cannot write a line itself.
pub const APO_SAID_PROPERTY: &str = "ApoSaid";
/// See [`APO_OFFERED_PROPERTY`].
pub const APO_TEXT_PROPERTY: &str = "ApoText";
/// See [`APO_OFFERED_PROPERTY`].
pub const APO_TICKED_PROPERTY: &str = "ApoTicked";
/// See [`APO_OFFERED_PROPERTY`].
pub const APO_SHOWN_PROPERTY: &str = "ApoShown";
/// See [`APO_OFFERED_PROPERTY`].
pub const APO_TOUCHED_PROPERTY: &str = "ApoTouched";
/// See [`APO_OFFERED_PROPERTY`].
pub const APO_ASKED_PROPERTY: &str = "ApoAsked";
/// The helper exit code meaning "pending removal": phase 1 cleared the endpoint lists, phase 2
/// waits for a Windows restart (the helper's `Exit::PendingRemoval`). Distinct from 0/2 so
/// `ApoUnhook` never treats it as a finished unhook and never removes the helper/DLL while the
/// registration is still loadable.
pub const APO_EXIT_PENDING_REMOVAL: u32 = 3;
/// The helper's value under `crossfx_core::apo::APO_STATE_KEY`: 1 while a removal waits for a
/// Windows restart.
pub const APO_PENDING_REMOVAL: &str = "PendingRemoval";
/// The one property a deferred action can read: what the package's `SetProperty` of the same name
/// as the action gave it (`FxvadOutcomeEnsure` gets `[FXVADRUNSTART]`).
pub const CUSTOM_ACTION_DATA: &str = "CustomActionData";

/// A GUID in the braced form the helper's `--record-id` takes (`{xxxxxxxx-xxxx-xxxx-xxxx-
/// xxxxxxxxxxxx}`, upper case), from its four fields.
#[must_use]
pub fn braced_guid(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> String {
    format!(
        "{{{data1:08X}-{data2:04X}-{data3:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        data4[0], data4[1], data4[2], data4[3], data4[4], data4[5], data4[6], data4[7]
    )
}

/// Removes one of the APO's files, or, while it is in use, renames it in its folder (a mapped DLL
/// can be) and has `queue` delete it under that name at the next Windows start. Never under its
/// own name: nothing takes the queued deletion back, so CrossFX installed again before the
/// restart would lose its new file at that start. A file that can be neither removed nor renamed
/// stays. Returns what was done, for the installation log.
fn remove_or_set_aside(
    path: &Path,
    remove: impl Fn(&Path) -> io::Result<()>,
    rename: impl Fn(&Path, &Path) -> io::Result<()>,
    queue: impl Fn(&Path) -> io::Result<()>,
) -> String {
    let Err(in_use) = remove(path) else {
        return "removed".to_owned();
    };
    let aside = (0_u32..)
        .map(|n| {
            let mut name = path.as_os_str().to_owned();
            name.push(format!(".{n}.del"));
            PathBuf::from(name)
        })
        .find(|aside| !aside.exists())
        .unwrap_or_else(|| path.with_extension("del"));
    if let Err(error) = rename(path, &aside) {
        return format!("could not be removed ({in_use}) or renamed ({error}); it stays");
    }
    let aside_name = aside.file_name().unwrap_or_default().to_string_lossy();
    match queue(&aside) {
        Ok(()) => format!(
            "is in use ({in_use}); renamed to {aside_name}, to be removed at the next restart"
        ),
        Err(error) => format!(
            "is in use ({in_use}); renamed to {aside_name}, whose removal could not be queued ({error})"
        ),
    }
}

/// Whether a file name is one [`remove_or_set_aside`] gives: a file of the APO that Windows
/// removes at its next start.
fn is_set_aside(name: &str) -> bool {
    [APO_DLL_NAME, APO_SETUP_EXE]
        .iter()
        .any(|file| name.starts_with(file) && name.ends_with(".del"))
}

/// Whether an uninstall ends with a request for a restart: the removal itself waits for one
/// (`pending_removal`, the helper's value), or only a file that was in use does.
fn restart_for_the_apo(pending_removal: Option<u32>, set_aside: bool) -> bool {
    pending_removal == Some(1) || set_aside
}

/// `FXVADRUNSTART` read back: a FILETIME in decimal, nothing else.
#[must_use]
pub fn parse_run_start(text: &str) -> Option<u64> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_run_id_is_a_guid_the_helper_takes() {
        let id = braced_guid(
            0x2B1F_0C7E,
            0x1111,
            0x4A2B,
            [0x8C, 0x3D, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01],
        );
        assert_eq!(id, "{2B1F0C7E-1111-4A2B-8C3D-000000000001}");
        let zero = braced_guid(0, 0, 0, [0; 8]);
        assert_eq!(zero, "{00000000-0000-0000-0000-000000000000}");
        assert_eq!(zero.len(), 38);
    }

    #[test]
    fn a_file_in_use_is_queued_for_removal_only_under_another_name() {
        use std::cell::RefCell;
        let path = Path::new(r"Q:\no such folder\crossfx_apo.dll");
        let busy = || Err(io::Error::from_raw_os_error(5));
        let calls = RefCell::new(Vec::new());
        let queue = |queued: &Path| {
            calls.borrow_mut().push(queued.to_path_buf());
            Ok(())
        };
        let aside = Path::new(r"Q:\no such folder\crossfx_apo.dll.0.del");

        let done = remove_or_set_aside(path, |_| Ok(()), |_, _| panic!("removed already"), queue);
        assert_eq!(done, "removed");
        assert!(calls.borrow().is_empty());

        let rename = |from: &Path, to: &Path| {
            assert_eq!((from, to), (path, aside));
            Ok(())
        };
        let done = remove_or_set_aside(path, |_| busy(), rename, queue);
        assert!(done.contains("renamed to crossfx_apo.dll.0.del"), "{done}");
        assert_eq!(calls.take(), [aside]);
        // ApoRestartCheck knows the file by its name and asks for the restart it needs.
        assert!(is_set_aside("crossfx_apo.dll.0.del"));
        assert!(is_set_aside("crossfx_apo.dll.old.12.del"));
        assert!(is_set_aside("crossfx-apo-setup.exe.0.del"));
        for name in ["crossfx_apo.dll", "crossfx_apo.dll.old", "notes.del"] {
            assert!(!is_set_aside(name), "{name}");
        }
        assert!(restart_for_the_apo(Some(1), false));
        assert!(restart_for_the_apo(None, true));
        assert!(!restart_for_the_apo(None, false) && !restart_for_the_apo(Some(0), false));

        // Neither removed nor renamed: the file's own name is never queued.
        let done = remove_or_set_aside(path, |_| busy(), |_, _| busy(), queue);
        assert!(done.contains("it stays"), "{done}");
        assert!(calls.borrow().is_empty());
    }

    #[test]
    fn the_run_start_reads_back_only_as_a_number() {
        assert_eq!(
            parse_run_start("133000000000000000"),
            Some(133_000_000_000_000_000)
        );
        assert_eq!(parse_run_start(" 42 "), Some(42));
        for bad in [
            "",
            " ",
            "-1",
            "1e5",
            "0x10",
            "12 34",
            "18446744073709551616",
        ] {
            assert_eq!(parse_run_start(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_property_names_are_the_packages() {
        let wxs = include_str!("../../../packaging/windows/crossfx.wxs");
        for name in [RUN_ID_PROPERTY, RUN_START_PROPERTY] {
            assert!(
                wxs.contains(&format!("[{name}]")) || wxs.contains(name),
                "{name}"
            );
        }
        // The CI legs read the run's id from the line FxvadRunInit logs.
        let legs = include_str!("../../../packaging/windows/driver-legs.ps1");
        assert!(legs.contains(&format!("FxvadRunInit: {RUN_ID_PROPERTY} = (")));
        for entry in ["FxvadRunInit", "FxvadRestartCheck", "FxvadOutcomeEnsure"] {
            assert!(
                wxs.contains(&format!("DllEntry=\"{entry}\"")),
                "the package calls {entry}"
            );
        }
        // The deferred action reads the run's start from the data its SetProperty gives it.
        assert!(wxs.contains("<SetProperty Id=\"FxvadOutcomeEnsure\""));
        assert!(wxs.contains(&format!("Value=\"[{RUN_START_PROPERTY}]\"")));
        assert_eq!(CUSTOM_ACTION_DATA, "CustomActionData");
        // SEC-A1: the deferred ApoRegister passes --run-start=[APORUNSTART] (driver form) and the
        // no-driver form passes not_run explicitly; no immediate ApoOutcomeInit action remains.
        assert!(wxs.contains(&format!(
            "register --from-installer --run-start=[{APO_RUN_START_PROPERTY}] --record-id [{APO_RUN_ID_PROPERTY}][{APO_SWITCH_PROPERTY}]\""
        )));
        assert!(wxs.contains(&format!(
            "register --from-installer --driver-outcome=not_run --record-id [{APO_RUN_ID_PROPERTY}][{APO_SWITCH_PROPERTY}]\""
        )));
        assert!(!wxs.contains("ApoOutcomeInit"));
        assert!(wxs.contains("DllEntry=\"WixQuietExec\" Execute=\"deferred\""));
        assert!(wxs.contains("After=\"FxvadOutcomeEnsure\""));
        // The value ApoRestartCheck reads is the one the helper writes.
        let helper = include_str!("../../crossfx-apo-setup/src/win.rs");
        assert!(helper.contains(&format!("dword(\"{APO_PENDING_REMOVAL}\")")));
    }

    #[test]
    fn the_apos_page_and_the_package_use_these_names() {
        let wxs = include_str!("../../../packaging/windows/crossfx.wxs");
        for entry in ["ApoCommandLine", "ApoOffer", "ApoAnswer", "ApoDecide"] {
            assert!(wxs.contains(&format!("DllEntry=\"{entry}\"")), "{entry}");
        }
        assert!(wxs.contains(&format!("<Feature Id=\"{}\"", apo_item::APO_FEATURE)));
        assert!(wxs.contains(&format!(
            "<Property Id=\"{APO_CHOICE_PROPERTY}\" Secure=\"yes\" />"
        )));
        for step in [apo_item::Step::Register, apo_item::Step::Remove] {
            assert!(wxs.contains(&format!(
                "{APO_STEP_PROPERTY} = &quot;{}&quot;",
                step.word()
            )));
        }
        assert!(wxs.contains(&format!(
            "Property=\"{APO_TICKED_PROPERTY}\" CheckBoxValue=\"1\""
        )));
        assert!(wxs.contains(&format!(
            "EnableCondition=\"{APO_OFFERED_PROPERTY}\" DisableCondition=\"NOT {APO_OFFERED_PROPERTY}\""
        )));
        assert!(wxs.contains(&format!("Text=\"[{APO_TEXT_PROPERTY}]\"")));
        assert!(wxs.contains(&format!("Property=\"{APO_TOUCHED_PROPERTY}\" Value=\"1\"")));
    }

    #[test]
    fn the_dll_delay_loads_what_the_apo_helper_does() {
        let list = |build: &'static str| {
            build
                .lines()
                .find(|line| line.starts_with("const DELAY_LOADED: "))
                .expect("a list")
        };
        assert_eq!(
            list(include_str!("../build.rs")),
            list(include_str!("../../crossfx-apo-setup/build.rs"))
        );
    }

    #[test]
    fn the_decline_actions_are_exported_and_the_package_schedules_them() {
        let wxs = include_str!("../../../packaging/windows/crossfx.wxs");
        assert!(wxs.contains("DllEntry=\"FxvadDeclineNote\""));
        assert!(wxs.contains("DllEntry=\"FxvadDeclinedState\""));
        assert!(wxs.contains("FxvadDeclined"));
        assert!(wxs.contains("Type=\"raw\""));
        for piece in wxs.split("<RegistrySearch").skip(1) {
            let tag = piece.split("/>").next().unwrap_or(piece);
            assert!(!tag.contains("Type=\"integer\""), "RegistrySearch: {tag}");
        }
        assert!(wxs.contains("FXVADDECLINED = &quot;#1&quot; AND WIX_UPGRADE_DETECTED"));
        assert!(!wxs.contains("FXVADDECLINED = 1"));
        assert!(wxs.contains("After=\"MigrateFeatureStates\""));
        assert!(wxs.contains("FXVADDECLINEDHANDLED"));
        assert_eq!(crossfx_core::fxvad::FXVAD_DECLINED, "FxvadDeclined");
        assert_eq!(DECLINED_HANDLED_PROPERTY, "FXVADDECLINEDHANDLED");
    }
}
