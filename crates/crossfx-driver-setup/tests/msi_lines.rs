//! The `.msi`'s command lines are the helper's (driver design rev 3 §3.5 item 5): every line
//! `packaging/windows/crossfx.wxs` runs the helper with, with `[FXVADRUNID]` and `[UserSID]` filled
//! in as Windows Installer fills them, parses as one of [`cli::USAGE`]'s, and the verbs are the ones
//! the design names. Nothing is run: the lines are only parsed.

#![cfg(windows)]

use crossfx_core::cable_names::{Lanes, Wish};
use crossfx_driver_setup::cli::{Command, parse};

const HELPER: &str = "[INSTALLFOLDER]crossfx-driver-setup.exe&quot;";

/// Every argument list the package gives the helper, as written, in order.
fn msi_lines() -> Vec<String> {
    // FxvadRemove's cmd.exe line names the helper once, as the loop variable %h.
    let helper = "&quot;[INSTALLFOLDER]crossfx-driver-setup.exe&quot;";
    let source = include_str!("../../../packaging/windows/crossfx.wxs").replace("\r\n", "\n");
    // Without CI's server build's own blocks (`<?ifdef CiServerDriverTest?>` … `<?endif?>`): its
    // actions run `cmd.exe`, not the helper (CiHideFxvadHelper renames the helper's file), and are
    // in no published package.
    let mut shipped = String::new();
    let mut rest = source.as_str();
    while let Some(start) = rest.find("<?ifdef CiServerDriverTest?>") {
        shipped.push_str(&rest[..start]);
        let after = &rest[start..];
        let end = after
            .find("<?endif?>")
            .map_or(after.len(), |at| at + "<?endif?>".len());
        rest = &after[end..];
    }
    shipped.push_str(rest);
    let wxs = shipped
        .replace(&format!("for %h in ({helper}) do @("), "@(")
        .replace("(%h ", &format!("({helper} "));
    wxs.match_indices(HELPER)
        .map(|(at, _)| {
            let rest = &wxs[at + HELPER.len()..];
            // A line ends where its value, its cmd.exe branch or its cmd.exe command does.
            let end = [")", "\"", "\n", " &amp; "]
                .iter()
                .filter_map(|end| rest.find(end))
                .min()
                .unwrap_or(rest.len());
            let line = rest[..end].trim();
            // The value's own closing quote (cmd.exe's /s /c "…"), as XML writes it, when it is
            // one too many.
            if line.matches("&quot;").count() % 2 == 1 {
                line.strip_suffix("&quot;")
                    .unwrap_or(line)
                    .trim()
                    .to_owned()
            } else {
                line.to_owned()
            }
        })
        .collect()
}

/// A line as Windows Installer formats it and as the helper's command line splits it.
fn formatted(line: &str, run_id: &str, user: &str) -> Vec<String> {
    line.replace("[FXVADRUNID]", run_id)
        .replace("&quot;[UserSID]&quot;", user)
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_line_the_msi_runs_the_helper_with_is_one_of_its_own() {
    let lines = msi_lines();
    let run_id = "{2B1F0C7E-1111-4A2B-8C3D-000000000001}";
    let mut parsed = Vec::new();
    for line in &lines {
        // A user's SID, and none (an empty UserSID, which reaches the helper as no value).
        for user in ["S-1-5-21-1-2-3-1001", ""] {
            let args = formatted(line, run_id, user);
            let command = parse(&args).unwrap_or_else(|error| panic!("{line:?}: {error}"));
            if user.is_empty() {
                continue;
            }
            parsed.push(command);
        }
    }
    let user = Some(Some("S-1-5-21-1-2-3-1001".to_owned()));
    let expected = [
        // FxvadInstall: the feature chosen, with this run's id; without one; the record's repair.
        Command::Install {
            owned_only: false,
            record_id: Some(run_id.to_owned()),
            msi_user: user.clone(),
        },
        Command::Install {
            owned_only: false,
            record_id: None,
            msi_user: user.clone(),
        },
        Command::Install {
            owned_only: true,
            record_id: None,
            msi_user: user,
        },
        // FxvadInstallRollback.
        Command::Rollback {
            record_id: run_id.to_owned(),
        },
        // CableNamesRestore.
        Command::CableNames {
            lanes: Lanes::default(),
            wish: Wish::default(),
        },
        // FxvadRemove: the dry run, then remove on 0 or 3, forget on 4 (foreign driver) or 15
        // (another session).
        Command::Remove { dry_run: true },
        Command::Remove { dry_run: false },
        Command::Remove { dry_run: false },
        Command::Forget,
        Command::Forget,
    ];
    assert_eq!(parsed, expected, "{lines:#?}");
}
