//! The command line (driver design rev 2 §3.2.1): a verb and a few switches, none of which steers
//! what the helper acts on — no INF path, hardware id, instance id or key. The only value a caller
//! passes is a `RecordId`, a GUID checked as one.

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
    /// `install [--owned-only] [--record-id <GUID>]`.
    Install {
        /// Rows 1–10 only.
        owned_only: bool,
        /// The `RecordId` for a new devnode.
        record_id: Option<String>,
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
    /// `--version`.
    Version,
}

/// The usage text.
pub const USAGE: &str = "usage: crossfx-driver-setup plan [--json] [--summary] [--owned-only]
       crossfx-driver-setup status [--json]
       crossfx-driver-setup install [--owned-only] [--record-id <GUID>]
       crossfx-driver-setup remove [--dry-run]
       crossfx-driver-setup forget
       crossfx-driver-setup rollback --record-id <GUID>";

/// Parse the arguments after the program's name.
///
/// # Errors
/// Why the line is not one of [`USAGE`]'s.
pub fn parse(args: &[String]) -> Result<Command, String> {
    let (verb, rest) = args.split_first().ok_or("no verb")?;
    let mut flags: Vec<&str> = Vec::new();
    let mut record_id = None;
    let mut iter = rest.iter();
    while let Some(arg) = iter.next() {
        if arg == "--record-id" {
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
                record_id: Some(ID.into())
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
