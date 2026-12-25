//! The command line (driver design rev 2 §3.2.1): a verb and a few switches, none of which steers
//! what the helper acts on — no INF path, hardware id, instance id or key. The only value a caller
//! passes is a `RecordId`, a GUID checked as one — and, to `cable-names`, the endpoints the lanes
//! stand on, which only choose between cables the helper has found itself (`crate::cable_names`).

use crossfx_core::cable_names::{Lanes, Stand, Wish};

/// A parsed command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// `plan [--json] [--summary] [--owned-only]`: read only.
    Plan {
        /// Print the JSON document.
        json: bool,
        /// Exit with the decision's code.
        summary: bool,
        /// Evaluate as `install --owned-only` would.
        owned_only: bool,
    },
    /// `install [--owned-only] [--record-id <GUID>] [--msi-user <SID>]`.
    Install {
        /// Rows 1–10 only.
        owned_only: bool,
        /// The `RecordId` for a new devnode.
        record_id: Option<String>,
        /// `--msi-user`: the `.msi` started the helper; its `UserSID` (`Some(None)`: passed empty
        /// or without a value). Only what the record's `DefaultsUser` says depends on it (D28).
        msi_user: Option<Option<String>>,
    },
    /// `remove [--dry-run]`.
    Remove {
        /// Change nothing; exit with what `remove` would do.
        dry_run: bool,
    },
    /// `forget`.
    Forget,
    /// `rollback --record-id <GUID>`.
    Rollback {
        /// The run to undo.
        record_id: String,
    },
    /// `cable-names (--restore | --give [--output <ID>] [--input <ID>] [--bare])`: the names of
    /// VB-Audio's cable, given or put back.
    CableNames {
        /// The endpoints that are to have CrossFX's names; a side that is not given is put back.
        lanes: Lanes,
        /// What the user wants; nothing with `--restore`.
        wish: Wish,
    },
    /// `--version`.
    Version,
}

/// The usage text.
pub const USAGE: &str = "usage: crossfx-driver-setup plan [--json] [--summary] [--owned-only]
       crossfx-driver-setup status [--json]
       crossfx-driver-setup install [--owned-only] [--record-id <GUID>] [--msi-user <SID>]
       crossfx-driver-setup remove [--dry-run]
       crossfx-driver-setup forget
       crossfx-driver-setup rollback --record-id <GUID>
       crossfx-driver-setup cable-names --restore
       crossfx-driver-setup cable-names --give [--output <ID>] [--input <ID>] [--bare]";

/// `cable-names`' own arguments.
fn cable_names(args: &[String]) -> Result<Command, String> {
    if args == ["--restore"] {
        return Ok(Command::CableNames {
            lanes: Lanes::default(),
            wish: Wish::default(),
        });
    }
    let Some(("--give", args)) = args.split_first().map(|(verb, args)| (verb.as_str(), args))
    else {
        return Err("cable-names needs --restore or --give".into());
    };
    let mut lanes = Lanes::UNUSED;
    let mut bare = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let lane = match arg.as_str() {
            "--output" => &mut lanes.output,
            "--input" => &mut lanes.input,
            "--bare" if !bare => {
                bare = true;
                continue;
            }
            _ => return Err(format!("cable-names does not take {arg:?} there")),
        };
        let id = iter
            .next()
            .filter(|id| crate::cable_names::is_endpoint_id(id))
            .ok_or_else(|| format!("{arg} needs an endpoint's ID"))?;
        if std::mem::replace(lane, Stand::On(id.clone())) != Stand::Unused {
            return Err(format!("{arg} given twice"));
        }
    }
    Ok(Command::CableNames {
        lanes,
        wish: Wish { names: true, bare },
    })
}

/// Parse the arguments after the program's name.
///
/// # Errors
/// Why the line is not one of [`USAGE`]'s.
pub fn parse(args: &[String]) -> Result<Command, String> {
    let (verb, rest) = args.split_first().ok_or("no verb")?;
    if verb == "cable-names" {
        return cable_names(rest);
    }
    let mut flags: Vec<&str> = Vec::new();
    let mut record_id = None;
    let mut msi_user: Option<Option<String>> = None;
    let mut iter = rest.iter().peekable();
    while let Some(arg) = iter.next() {
        if arg == "--msi-user" {
            // The .msi's `UserSID`, which may be empty (nobody signed in): an empty value, or none
            // before the next switch, is "no user". Its form is judged where it is used.
            let value = iter
                .next_if(|v| !v.starts_with("--"))
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty());
            if msi_user.replace(value).is_some() {
                return Err("--msi-user given twice".into());
            }
        } else if arg == "--record-id" {
            let id = iter.next().ok_or("--record-id needs a GUID")?;
            if !crate::engine::is_guid(id) {
                return Err(format!("{id:?} is not a GUID"));
            }
            if record_id.replace(id.clone()).is_some() {
                return Err("--record-id given twice".into());
            }
        } else if flags.contains(&arg.as_str()) {
            return Err(format!("{arg} given twice"));
        } else {
            flags.push(arg);
        }
    }
    let allow = |allowed: &[&str], id: bool| -> Result<(), String> {
        if let Some(bad) = flags.iter().find(|f| !allowed.contains(f)) {
            return Err(format!("{verb} does not take {bad}"));
        }
        if !id && record_id.is_some() {
            return Err(format!("{verb} does not take --record-id"));
        }
        if verb != "install" && msi_user.is_some() {
            return Err(format!("{verb} does not take --msi-user"));
        }
        Ok(())
    };
    let has = |flag: &str| flags.contains(&flag);
    match verb.as_str() {
        "plan" => {
            allow(&["--json", "--summary", "--owned-only"], false)?;
            Ok(Command::Plan {
                json: has("--json"),
                summary: has("--summary"),
                owned_only: has("--owned-only"),
            })
        }
        // rev 2's read-only `status`: the same read as `plan`, for the `.msi`'s log (rev 3 §3.5's
        // table, "status --json").
        "status" => {
            allow(&["--json"], false)?;
            Ok(Command::Plan {
                json: has("--json"),
                summary: false,
                owned_only: false,
            })
        }
        "install" => {
            allow(&["--owned-only"], true)?;
            Ok(Command::Install {
                owned_only: has("--owned-only"),
                record_id,
                msi_user,
            })
        }
        "remove" => {
            allow(&["--dry-run"], false)?;
            Ok(Command::Remove {
                dry_run: has("--dry-run"),
            })
        }
        "forget" => {
            allow(&[], false)?;
            Ok(Command::Forget)
        }
        "rollback" => {
            allow(&[], true)?;
            Ok(Command::Rollback {
                record_id: record_id.ok_or("rollback needs --record-id <GUID>")?,
            })
        }
        "--version" => {
            allow(&[], false)?;
            Ok(Command::Version)
        }
        other => Err(format!("unknown verb {other:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> Result<Command, String> {
        parse(
            &text
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>(),
        )
    }

    const ID: &str = "{2B1F0C7E-1111-4A2B-8C3D-000000000001}";

    #[test]
    fn every_verb_parses_with_its_switches() {
        assert_eq!(
            line("plan --json --summary"),
            Ok(Command::Plan {
                json: true,
                summary: true,
                owned_only: false
            })
        );
        assert_eq!(
            line(&format!("install --owned-only --record-id {ID}")),
            Ok(Command::Install {
                owned_only: true,
                record_id: Some(ID.into()),
                msi_user: None,
            })
        );
        assert_eq!(
            line("remove --dry-run"),
            Ok(Command::Remove { dry_run: true })
        );
        assert_eq!(line("forget"), Ok(Command::Forget));
        assert_eq!(
            line("status --json"),
            Ok(Command::Plan {
                json: true,
                summary: false,
                owned_only: false
            })
        );
        assert_eq!(
            line(&format!("rollback --record-id {ID}")),
            Ok(Command::Rollback {
                record_id: ID.into()
            })
        );
    }

    #[test]
    fn the_cable_s_names_take_endpoints_and_nothing_else() {
        const IN: &str = "{0.0.0.00000000}.{da28be9b-345d-4dd8-92be-ea1f9fcc7c74}";
        const OUT: &str = "{0.0.1.00000000}.{78196f6d-11e9-4be4-a58d-f2e4de5f0216}";
        // A side that is not given is one no lane has a use for: its name goes back.
        let stand = |id: Option<&str>| id.map_or(Stand::Unused, |id| Stand::On(id.to_owned()));
        let names = |output: Option<&str>, input: Option<&str>, bare: bool| {
            Ok(Command::CableNames {
                lanes: Lanes {
                    output: stand(output),
                    input: stand(input),
                },
                wish: Wish { names: true, bare },
            })
        };
        assert_eq!(
            line("cable-names --restore"),
            Ok(Command::CableNames {
                lanes: Lanes::default(),
                wish: Wish::default()
            })
        );
        assert_eq!(
            line(&format!(
                "cable-names --give --output {IN} --input {OUT} --bare"
            )),
            names(Some(IN), Some(OUT), true)
        );
        assert_eq!(
            line(&format!("cable-names --give --input {OUT}")),
            names(None, Some(OUT), false)
        );
        for bad in [
            "cable-names".to_owned(),
            "cable-names --bare".to_owned(),
            "cable-names --restore --bare".to_owned(),
            "cable-names --give --restore".to_owned(),
            "cable-names --give --output".to_owned(),
            "cable-names --give --output CrossFX".to_owned(),
            format!("cable-names --give --output {IN} --output {IN}"),
            format!("cable-names --give --output {IN} --name Mine"),
            format!("cable-names {IN}"),
        ] {
            assert!(line(&bad).is_err(), "{bad}");
        }
    }

    /// T-U32's helper rows (D28): the `.msi` passes Windows Installer's `UserSID`, which may be
    /// empty; only `install` takes it.
    #[test]
    fn the_msi_passes_its_user_sid_to_install_only() {
        let install = |msi_user: Option<Option<&str>>, record_id: Option<&str>| {
            Ok(Command::Install {
                owned_only: false,
                record_id: record_id.map(str::to_owned),
                msi_user: msi_user.map(|u| u.map(str::to_owned)),
            })
        };
        assert_eq!(
            line(&format!(
                "install --record-id {ID} --msi-user S-1-5-21-1-2-3-1001"
            )),
            install(Some(Some("S-1-5-21-1-2-3-1001")), Some(ID))
        );
        assert_eq!(
            parse(&["install".into(), "--msi-user".into(), String::new()]),
            install(Some(None), None)
        );
        assert_eq!(line("install --msi-user"), install(Some(None), None));
        // A switch after it is not taken for its value.
        assert_eq!(
            line(&format!("install --msi-user --record-id {ID}")),
            install(Some(None), Some(ID))
        );
        // Its form is judged where it is used (`defaults`), never a refusal of the install.
        assert_eq!(
            line("install --msi-user S-1-5-18"),
            install(Some(Some("S-1-5-18")), None)
        );
        assert_eq!(line("install"), install(None, None));
        for bad in [
            "install --msi-user S-1-5-18 --msi-user S-1-5-18",
            "plan --msi-user S-1-5-21-1-2-3-1001",
            "remove --msi-user S-1-5-21-1-2-3-1001",
            "status --msi-user",
        ] {
            assert!(line(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn nothing_that_could_steer_the_helper_is_taken() {
        for bad in [
            "",
            "install C:\\x\\fxvad.inf",
            "install --hwid ROOT\\FXVAD",
            "remove --instance ROOT\\MEDIA\\0001",
            "rollback",
            "rollback --record-id not-a-guid",
            "rollback --record-id {2B1F0C7E-1111-4A2B-8C3D-00000000000}",
            "plan --dry-run",
            "plan --record-id {2B1F0C7E-1111-4A2B-8C3D-000000000001}",
            "remove --dry-run --dry-run",
            "forget --dry-run",
            "uninstall",
        ] {
            assert!(line(bad).is_err(), "{bad:?}");
        }
    }
}
