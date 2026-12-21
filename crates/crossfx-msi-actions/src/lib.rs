//! `crossfx_msi_actions.dll`: the three custom actions of CrossFX's `.msi` in its build with
//! FxSound LLC's driver (driver design rev 3 §3.5 item 5). Everything that changes the system is the
//! helper's, `crossfx-driver-setup.exe`, which the package's deferred actions run through WiX's
//! `WixQuietExec`; these only fill in what Windows Installer itself cannot:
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
//!   writes its own outcome with.
//!
//! The first two read and write nothing else than they say; the third writes only those two values
//! and only in that case. None can fail the installation: each logs what it did and returns
//! success whatever happened (the package also schedules them with `Return="ignore"`). Without
//! `FXVADRUNID` the helper makes its own `RecordId` and the rollback action is not scheduled;
//! without the restart the helper's outcome still tells CrossFX's first start that the driver
//! waits for one.
//!
//! Windows only: on every other target this library is empty.

#![cfg_attr(not(windows), allow(rustdoc::broken_intra_doc_links))]
#![cfg(windows)]

mod msi;

pub use msi::{
    ApoOutcomeInit, ApoRunInit, ApoUnhook, FxvadDeclineNote, FxvadDeclinedState,
    FxvadOutcomeEnsure, FxvadRestartCheck, FxvadRunInit,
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
/// The property `ApoRunInit` sets to this run's start, a UTC FILETIME in decimal.
pub const APO_RUN_START_PROPERTY: &str = "APORUNSTART";
/// The property `ApoRunInit`/`ApoOutcomeInit` set to this run's `--driver-outcome`.
pub const APO_DRIVER_OUTCOME_PROPERTY: &str = "APODRIVEROUTCOME";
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
