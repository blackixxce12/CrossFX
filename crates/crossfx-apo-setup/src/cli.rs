//! The command line (APO design rev 4 R4-D41): a verb and a few switches, **none of which names a
//! DLL, path, CLSID, key or endpoint** — those are compiled in. `--dll` is rejected explicitly.
//! The only free values are `--record-id`, a run id checked leniently (ASCII hex digits and
//! hyphens, bounded), and `--driver-outcome`, a code or `not_run`.

use std::fmt;

use crossfx_core::apo_vendor::VendorMode;

use crate::decide::DriverOutcome;
use crate::settings::{Request, Setup};

/// What the user said of an installer's item (`--apo`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ItemChoice {
    /// Nothing (no switch): the installer decides by itself, as before there was a choice.
    #[default]
    Auto,
    /// `on`: ticked.
    On,
    /// `off`: unticked; remembered as the user's removal is.
    Off,
    /// `keep`: the item was not offered, so nothing is added and nothing remembered.
    Keep,
}

/// A parsed command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// `plan [--json]`: read only, no elevation, never writes.
    Plan {
        /// Print the JSON document.
        json: bool,
    },
    /// `status [--json]`: identical to `plan` in 1.2.0.
    Status {
        /// Print the JSON document.
        json: bool,
    },
    /// `offer`: read only, no elevation, never writes; what the installers may offer here
    /// ([`crate::offer`]).
    Offer,
    /// `register [--from-installer] [--driver-outcome=<code|not_run>] [--run-start=<FILETIME>]
    /// [--record-id=<GUID>] [--restart-audio] [--no-restart]` (the app's explicit set-up uses it
    /// without `--from-installer`).
    Register {
        /// Called by the installer after the driver step.
        from_installer: bool,
        /// The driver step's outcome of this run.
        driver_outcome: DriverOutcome,
        /// When set (`--run-start`), the helper reads this run's driver outcome from the compiled
        /// `HKLM\SOFTWARE\CrossFX` values at deferred-action execution time: `FxvadOutcome` when
        /// `FxvadOutcomeTime >= run_start`, else `not_run` (the `.msi` deferred action cannot rely
        /// on an immediate property computed before the deferred driver step). Takes no path.
        run_start: Option<u64>,
        /// The run id to record (`register --record-id` is the app's own set-up run id).
        record_id: Option<String>,
        /// The user confirmed the brief sound stop (never passed by installers).
        restart_audio: bool,
        /// Never restart Audiosrv, even with `--restart-audio`.
        no_restart: bool,
        /// `--capture-only` (1.2.1): only the microphone capture APO (no render registration).
        capture_only: bool,
        /// `--apo=<on|off|keep>`: the installer's APO item (only with `--from-installer`).
        apo: ItemChoice,
    },
    /// `repair [--record-id=<GUID>] [--restart-audio] [--no-restart]` (path E, «Восстановить» /
    /// «Запустить сейчас…» with `--restart-audio`), optionally `--capture-only`.
    Repair {
        /// The run id to record.
        record_id: Option<String>,
        /// The user confirmed the brief sound stop.
        restart_audio: bool,
        /// Never restart Audiosrv, even with `--restart-audio`.
        no_restart: bool,
        /// `--capture-only` (1.2.1): only the microphone capture APO.
        capture_only: bool,
        /// What the user agreed to change beyond the registration: `--microphone-effects`,
        /// `--microphone-raw`, `--microphone-enhancements`, `--microphone-exclusive`,
        /// `--microphone-previous-port`, `--output-enhancements`, `--output-exclusive`. Each has
        /// fixed values only.
        setup: Setup,
    },
    /// `remove [--restart-audio] [--no-restart] [--capture-only | --render-only]`
    /// («Удалить APO…»; 1.2.1 removes one side at a time from the two audio tabs, all without
    /// flags).
    Remove {
        /// The user confirmed the brief sound stop.
        restart_audio: bool,
        /// Never restart Audiosrv, even with `--restart-audio`.
        no_restart: bool,
        /// `--capture-only`: remove only the microphone capture registration.
        capture_only: bool,
        /// `--render-only`: remove only the render registration.
        render_only: bool,
    },
    /// `unhook [--record-id=<GUID>] [--restart-audio] [--no-restart]` (installers' uninstall, or
    /// rollback of the run `--record-id`).
    Unhook {
        /// With a value: rollback only that run's additions (no restart). Without: full unhook.
        record_id: Option<String>,
        /// The user (or the installer) allows the brief sound stop.
        restart_audio: bool,
        /// Never restart Audiosrv, even with `--restart-audio`.
        no_restart: bool,
    },
    /// `--version`: prints `crossfx-apo-setup <version>`.
    Version,
    /// Hidden one-time finalizer scheduled by the helper for a pending removal (the startup task
    /// runs `crossfx-apo-setup.exe finalize` as LocalSystem). Takes no arguments; never advertised
    /// in the usage text; requires elevation, placement and the lock, checks `EngineState` pending
    /// removal and the boot marker, verifies the render lists are clean, deletes COM/AudioEngine,
    /// context keys, journal and `EngineState`, drops the scheduled task, and for an
    /// uninstaller-created pending removal schedules the fixed file cleanup after this process
    /// exits.
    Finalize,
    /// Hidden SYSTEM task verb (`CrossFX Engine Repair`, design rev 4 §6.4 / W12): takes no
    /// arguments and is never advertised in the usage text. Reads the console user's
    /// `mic_apo_due` once and removes the capture APO registrations when it says that a cable
    /// carries the microphone; never adds, never restarts audio, never touches foreign values.
    TaskC,
}

impl Command {
    /// Whether the verb changes the system (and so needs elevation, placement and the lock).
    #[must_use]
    pub const fn is_mutating(&self) -> bool {
        matches!(
            self,
            Self::Register { .. }
                | Self::Repair { .. }
                | Self::Remove { .. }
                | Self::Unhook { .. }
                | Self::Finalize
                | Self::TaskC
        )
    }

    /// The verb's name for usage errors and logs.
    #[must_use]
    pub const fn verb(&self) -> &'static str {
        match self {
            Self::Plan { .. } => "plan",
            Self::Status { .. } => "status",
            Self::Offer => "offer",
            Self::Register { .. } => "register",
            Self::Repair { .. } => "repair",
            Self::Remove { .. } => "remove",
            Self::Unhook { .. } => "unhook",
            Self::Version => "--version",
            Self::Finalize => "finalize",
            Self::TaskC => "task-c",
        }
    }
}

/// The usage text.
pub const USAGE: &str = "usage: crossfx-apo-setup plan [--json]
       crossfx-apo-setup status [--json]
       crossfx-apo-setup offer
       crossfx-apo-setup register [--from-installer [--apo=<on|off|keep>]] [--driver-outcome=<code|not_run>] [--run-start=<FILETIME>] [--record-id=<GUID>] [--restart-audio] [--no-restart] [--capture-only]
       crossfx-apo-setup repair [--record-id=<GUID>] [--restart-audio] [--no-restart] [--capture-only]
                [--microphone-effects=beside|instead] [--microphone-raw=on|off] [--microphone-enhancements=on]
                [--microphone-exclusive=block|allow] [--microphone-previous-port]
                [--output-enhancements=on] [--output-exclusive=block|allow]
       crossfx-apo-setup remove [--restart-audio] [--no-restart] [--capture-only | --render-only]
       crossfx-apo-setup unhook [--record-id=<GUID>] [--restart-audio] [--no-restart]
       crossfx-apo-setup --version";

/// The longest accepted run id, braces included.
pub const RECORD_ID_MAX_LEN: usize = 66;

/// Validate a `--record-id` leniently (correction to the rev 4 text): an optional surrounding
/// `{`…`}`, inside only ASCII hex digits and hyphens, non-empty and bounded; returns the id
/// without braces. Anything else is refused (exit 10). It never names a path or a key.
///
/// # Errors
/// Why the text is not a run id.
pub fn parse_record_id(text: &str) -> Result<String, String> {
    if text.is_empty() || text.len() > RECORD_ID_MAX_LEN {
        return Err("--record-id must be a non-empty bounded hex/hyphen id".into());
    }
    let inner = text
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
        .unwrap_or(text);
    if inner.is_empty() || inner.len() > 64 {
        return Err("--record-id must be a non-empty bounded hex/hyphen id".into());
    }
    if !inner.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return Err("--record-id may contain only ASCII hex digits and hyphens".into());
    }
    Ok(inner.to_owned())
}

/// A FILETIME in decimal (the installer's `FXVADRUNSTART`): digits only, bounded, non-empty.
///
/// # Errors
/// Why the text is not a FILETIME.
pub fn parse_run_start(text: &str) -> Result<u64, String> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "--run-start wants a decimal FILETIME, not {text:?}"
        ));
    }
    if text.len() > 20 {
        return Err("--run-start is too large".into());
    }
    text.parse()
        .map_err(|_| format!("--run-start: {text:?} is not a FILETIME"))
}

fn parse_driver_outcome(text: &str) -> Result<DriverOutcome, String> {
    if text == "not_run" {
        return Ok(DriverOutcome::NotRun);
    }
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "--driver-outcome wants a non-negative code or not_run, not {text:?}"
        ));
    }
    if text.len() > 10 {
        return Err("--driver-outcome code is too large".into());
    }
    let code: u32 = text
        .parse()
        .map_err(|_| format!("--driver-outcome: {text:?} is not a code"))?;
    Ok(DriverOutcome::Code(code))
}

fn parse_item_choice(text: &str) -> Result<ItemChoice, String> {
    match text {
        "on" => Ok(ItemChoice::On),
        "off" => Ok(ItemChoice::Off),
        "keep" => Ok(ItemChoice::Keep),
        _ => Err(format!("--apo wants on, off or keep, not {text:?}")),
    }
}

/// One parsed switch of the line.
struct Switches {
    flags: Vec<String>,
    values: Vec<(String, String)>,
}

impl Switches {
    fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f == flag)
    }

    fn value(&self, name: &str) -> Option<&str> {
        self.values
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// `name`'s value among `choices`, or an error that lists them.
fn parse_choice<T: Copy>(
    switches: &Switches,
    name: &str,
    choices: &[(&str, T)],
) -> Result<Option<T>, String> {
    let Some(text) = switches.value(name) else {
        return Ok(None);
    };
    choices
        .iter()
        .find(|(key, _)| *key == text)
        .map(|(_, value)| Some(*value))
        .ok_or_else(|| {
            let keys: Vec<&str> = choices.iter().map(|(key, _)| *key).collect();
            format!("{name} wants {}, not {text:?}", keys.join(" or "))
        })
}

fn parse_setup(switches: &Switches, capture_only: bool) -> Result<Setup, String> {
    const ON: &[(&str, bool)] = &[("on", true)];
    const ON_OFF: &[(&str, bool)] = &[("on", true), ("off", false)];
    const EXCLUSIVE: &[(&str, bool)] = &[("block", true), ("allow", false)];
    let setup = Setup {
        microphone: Request {
            vendor: parse_choice(
                switches,
                "--microphone-effects",
                &[
                    (VendorMode::Beside.key(), VendorMode::Beside),
                    (VendorMode::Instead.key(), VendorMode::Instead),
                ],
            )?,
            raw: parse_choice(switches, "--microphone-raw", ON_OFF)?,
            enhancements: parse_choice(switches, "--microphone-enhancements", ON)?.is_some(),
            exclusive_blocked: parse_choice(switches, "--microphone-exclusive", EXCLUSIVE)?,
            from_previous_port: switches.has("--microphone-previous-port"),
        },
        output: Request {
            enhancements: parse_choice(switches, "--output-enhancements", ON)?.is_some(),
            exclusive_blocked: parse_choice(switches, "--output-exclusive", EXCLUSIVE)?,
            ..Request::default()
        },
    };
    if capture_only && !setup.output.is_empty() {
        return Err(
            "--capture-only does not take --output-enhancements or --output-exclusive".into(),
        );
    }
    Ok(setup)
}

/// Parse the arguments after the program's name.
///
/// # Errors
/// Why the line is not one of [`USAGE`]'s.
pub fn parse(args: &[String]) -> Result<Command, String> {
    let (verb, rest) = args.split_first().ok_or("no verb")?;
    if verb == "--version" {
        if let Some(extra) = rest.first() {
            return Err(format!("--version takes no arguments (got {extra:?})"));
        }
        return Ok(Command::Version);
    }
    if verb == "--dll" || verb.starts_with("--dll=") {
        return Err(
            "--dll is not an option: the DLL path is compiled in (<ProgramFiles>\\CrossFX\\crossfx_apo.dll)"
                .into(),
        );
    }
    let allowed_flags: &[&str] = match verb.as_str() {
        "plan" | "status" => &["--json"],
        "register" => &[
            "--from-installer",
            "--restart-audio",
            "--no-restart",
            "--capture-only",
        ],
        "repair" => &[
            "--restart-audio",
            "--no-restart",
            "--capture-only",
            "--microphone-previous-port",
        ],
        "remove" => &[
            "--restart-audio",
            "--no-restart",
            "--capture-only",
            "--render-only",
        ],
        "unhook" => &["--restart-audio", "--no-restart"],
        "offer" | "finalize" | "task-c" => &[],
        other => return Err(format!("unknown verb {other:?}")),
    };
    let allowed_values: &[&str] = match verb.as_str() {
        "register" => &["--driver-outcome", "--run-start", "--record-id", "--apo"],
        "repair" => &[
            "--record-id",
            "--microphone-effects",
            "--microphone-raw",
            "--microphone-enhancements",
            "--microphone-exclusive",
            "--output-enhancements",
            "--output-exclusive",
        ],
        "unhook" => &["--record-id"],
        _ => &[],
    };
    let mut switches = Switches {
        flags: Vec::new(),
        values: Vec::new(),
    };
    let mut iter = rest.iter();
    while let Some(arg) = iter.next() {
        if arg == "--dll" || arg.starts_with("--dll=") {
            return Err(
                "--dll is not an option: the DLL path is compiled in (<ProgramFiles>\\CrossFX\\crossfx_apo.dll)"
                    .into(),
            );
        }
        let (name, inline_value) = match arg.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (arg.as_str(), None),
        };
        if !name.starts_with("--") {
            return Err(format!(
                "unexpected argument {arg:?}: no argument names a path, key or CLSID"
            ));
        }
        if allowed_values.contains(&name) {
            let value = match inline_value {
                Some(value) => value.to_owned(),
                None => iter
                    .next()
                    .ok_or_else(|| format!("{name} needs a value"))?
                    .clone(),
            };
            if !allowed_values.contains(&name) {
                return Err(format!("{verb} does not take {name}"));
            }
            if switches.values.iter().any(|(n, _)| n == name) {
                return Err(format!("{name} given twice"));
            }
            switches.values.push((name.to_owned(), value));
        } else if allowed_flags.contains(&name) {
            if inline_value.is_some() {
                return Err(format!("{name} takes no value"));
            }
            if switches.has(name) {
                return Err(format!("{name} given twice"));
            }
            switches.flags.push(name.to_owned());
        } else if matches!(name, "--record-id" | "--driver-outcome") {
            return Err(format!("{verb} does not take {name}"));
        } else {
            return Err(format!("unknown argument {arg:?}"));
        }
    }
    let record_id = switches
        .value("--record-id")
        .map(parse_record_id)
        .transpose()?;
    let driver_outcome = match switches.value("--driver-outcome") {
        Some(text) => parse_driver_outcome(text)?,
        None => DriverOutcome::NotRun,
    };
    let run_start = switches
        .value("--run-start")
        .map(parse_run_start)
        .transpose()?;
    if run_start.is_some() && switches.value("--driver-outcome").is_some() {
        return Err("--run-start and --driver-outcome are mutually exclusive".into());
    }
    let from_installer = switches.has("--from-installer");
    if run_start.is_some() && !from_installer {
        return Err("--run-start is only for register --from-installer".into());
    }
    let apo = match switches.value("--apo") {
        Some(text) => parse_item_choice(text)?,
        None => ItemChoice::Auto,
    };
    if apo != ItemChoice::Auto && !from_installer {
        return Err("--apo is only for register --from-installer".into());
    }
    let restart_audio = switches.has("--restart-audio");
    let no_restart = switches.has("--no-restart");
    let capture_only = switches.has("--capture-only");
    let render_only = switches.has("--render-only");
    let json = switches.has("--json");
    if capture_only && verb == "register" {
        if from_installer {
            return Err("--capture-only is not for register --from-installer".into());
        }
        if switches.value("--driver-outcome").is_some() || run_start.is_some() {
            return Err("--capture-only does not take --driver-outcome or --run-start".into());
        }
    }
    if capture_only && render_only {
        return Err("--capture-only and --render-only are mutually exclusive".into());
    }
    match verb.as_str() {
        "plan" => Ok(Command::Plan { json }),
        "status" => Ok(Command::Status { json }),
        "offer" => Ok(Command::Offer),
        "register" => Ok(Command::Register {
            from_installer,
            driver_outcome,
            run_start,
            record_id,
            restart_audio,
            no_restart,
            capture_only,
            apo,
        }),
        "repair" => Ok(Command::Repair {
            record_id,
            restart_audio,
            no_restart,
            capture_only,
            setup: parse_setup(&switches, capture_only)?,
        }),
        "remove" => Ok(Command::Remove {
            restart_audio,
            no_restart,
            capture_only,
            render_only,
        }),
        "unhook" => Ok(Command::Unhook {
            record_id,
            restart_audio,
            no_restart,
        }),
        "finalize" => Ok(Command::Finalize),
        "task-c" => Ok(Command::TaskC),
        other => Err(format!("unknown verb {other:?}")),
    }
}

impl fmt::Display for DriverOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRun => f.write_str("not_run"),
            Self::Code(code) => write!(f, "{code}"),
        }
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
    fn repair_takes_only_fixed_choices_for_what_it_changes() {
        let Ok(Command::Repair { setup, .. }) = line(
            "repair --capture-only --microphone-effects=beside --microphone-raw=off \
             --microphone-enhancements=on --microphone-exclusive=block --microphone-previous-port",
        ) else {
            panic!("the microphone's switches");
        };
        assert_eq!(
            setup,
            Setup {
                microphone: Request {
                    vendor: Some(VendorMode::Beside),
                    raw: Some(false),
                    enhancements: true,
                    exclusive_blocked: Some(true),
                    from_previous_port: true,
                },
                output: Request::default(),
            }
        );
        let Ok(Command::Repair { setup, .. }) =
            line("repair --output-enhancements=on --output-exclusive allow")
        else {
            panic!("the output's switches");
        };
        assert_eq!(
            setup.output,
            Request {
                enhancements: true,
                exclusive_blocked: Some(false),
                ..Request::default()
            }
        );
        for wrong in [
            "repair --microphone-effects=none",
            "repair --microphone-effects",
            "repair --microphone-enhancements=off",
            "repair --microphone-raw={9E90EA20-B493-4FD1-A1A8-7E1361A956CF}",
            "repair --microphone-previous-port=1",
            "repair --microphone-raw=on --microphone-raw=off",
            "repair --capture-only --output-exclusive=block",
            "register --microphone-raw=on",
            "remove --output-exclusive=allow",
            "unhook --microphone-effects=instead",
            "status --microphone-raw=on",
        ] {
            assert!(line(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn every_verb_parses_with_its_switches() {
        assert_eq!(line("plan --json"), Ok(Command::Plan { json: true }));
        assert_eq!(line("status"), Ok(Command::Status { json: false }));
        assert_eq!(line("status --json"), Ok(Command::Status { json: true }));
        assert_eq!(
            line(&format!(
                "register --from-installer --driver-outcome=30 --record-id={ID} --restart-audio --no-restart"
            )),
            Ok(Command::Register {
                from_installer: true,
                driver_outcome: DriverOutcome::Code(30),
                run_start: None,
                record_id: Some("2B1F0C7E-1111-4A2B-8C3D-000000000001".into()),
                restart_audio: true,
                no_restart: true,
                capture_only: false,
                apo: ItemChoice::Auto,
            })
        );
        assert_eq!(
            line("register --driver-outcome not_run"),
            Ok(Command::Register {
                from_installer: false,
                driver_outcome: DriverOutcome::NotRun,
                run_start: None,
                record_id: None,
                restart_audio: false,
                no_restart: false,
                capture_only: false,
                apo: ItemChoice::Auto,
            })
        );
        assert_eq!(
            line("register --capture-only --restart-audio --record-id=abc123"),
            Ok(Command::Register {
                from_installer: false,
                driver_outcome: DriverOutcome::NotRun,
                run_start: None,
                record_id: Some("abc123".into()),
                restart_audio: true,
                no_restart: false,
                capture_only: true,
                apo: ItemChoice::Auto,
            })
        );
        assert_eq!(
            line("repair --capture-only --restart-audio"),
            Ok(Command::Repair {
                record_id: None,
                restart_audio: true,
                no_restart: false,
                capture_only: true,
                setup: Setup::default(),
            })
        );
        assert_eq!(
            line("remove --capture-only --restart-audio"),
            Ok(Command::Remove {
                restart_audio: true,
                no_restart: false,
                capture_only: true,
                render_only: false,
            })
        );
        assert_eq!(
            line("remove --render-only --restart-audio"),
            Ok(Command::Remove {
                restart_audio: true,
                no_restart: false,
                capture_only: false,
                render_only: true,
            })
        );
        assert_eq!(
            line(
                "register --from-installer --run-start=133000000000000000 --record-id={2B1F0C7E-1111-4A2B-8C3D-000000000001}"
            ),
            Ok(Command::Register {
                from_installer: true,
                driver_outcome: DriverOutcome::NotRun,
                run_start: Some(133_000_000_000_000_000),
                record_id: Some("2B1F0C7E-1111-4A2B-8C3D-000000000001".into()),
                restart_audio: false,
                no_restart: false,
                capture_only: false,
                apo: ItemChoice::Auto,
            })
        );
        assert_eq!(line("finalize"), Ok(Command::Finalize));
        assert!(Command::Finalize.is_mutating());
        assert_eq!(
            line(&format!("repair --record-id {ID} --restart-audio")),
            Ok(Command::Repair {
                record_id: Some("2B1F0C7E-1111-4A2B-8C3D-000000000001".into()),
                restart_audio: true,
                no_restart: false,
                capture_only: false,
                setup: Setup::default(),
            })
        );
        assert_eq!(
            line("remove --no-restart"),
            Ok(Command::Remove {
                restart_audio: false,
                no_restart: true,
                capture_only: false,
                render_only: false,
            })
        );
        assert_eq!(
            line("unhook --record-id=abc123 --restart-audio"),
            Ok(Command::Unhook {
                record_id: Some("abc123".into()),
                restart_audio: true,
                no_restart: false,
            })
        );
        assert_eq!(line("--version"), Ok(Command::Version));
    }

    #[test]
    fn the_installers_question_and_the_users_answer_parse() {
        assert_eq!(line("offer"), Ok(Command::Offer));
        assert!(!Command::Offer.is_mutating());
        for (text, choice) in [
            ("", ItemChoice::Auto),
            (" --apo=on", ItemChoice::On),
            (" --apo=off", ItemChoice::Off),
            (" --apo keep", ItemChoice::Keep),
        ] {
            let parsed = line(&format!(
                "register --from-installer --driver-outcome=0 --record-id={ID}{text}"
            ));
            assert!(
                matches!(parsed, Ok(Command::Register { apo, .. }) if apo == choice),
                "{parsed:?}"
            );
        }
    }

    #[test]
    fn no_argument_names_a_dll_path_clsid_or_key() {
        for bad in [
            "",
            "install",
            "uninstall",
            "plan C:\\x\\crossfx_apo.dll",
            "plan --dll",
            "plan --dll=C:\\x\\crossfx_apo.dll",
            "register --dll C:\\x\\crossfx_apo.dll",
            "register --dll=C:\\x\\crossfx_apo.dll",
            "repair --dll=x.dll",
            "unhook --clsid={91BC3E81-F29D-42B3-BA25-D4B37A334F0A}",
            "remove --key=SOFTWARE\\CrossFX\\Engine",
            "remove --endpoint={x}",
            "plan --json --json",
            "plan --no-restart",
            "plan --record-id abc",
            "status --from-installer",
            "register --json",
            "register --from-installer --from-installer",
            "register --run-start",
            "register --from-installer --run-start=",
            "register --from-installer --run-start=abc",
            "register --from-installer --run-start=18446744073709551616",
            "register --from-installer --run-start=1 --run-start=2",
            "register --from-installer --driver-outcome=0 --run-start=1",
            "register --run-start=1",
            "finalize --json",
            "finalize --restart-audio",
            "finalize extra",
            "finalize --dll=x",
            "register --driver-outcome=-1",
            "register --driver-outcome=0x1e",
            "register --driver-outcome=abc",
            "register --driver-outcome=99999999999",
            "register --record-id not-a-guid",
            "register --record-id {abc",
            "register --record-id a_b",
            "register --record-id",
            "register --record-id=",
            "register --from-installer=yes",
            "register --apo=on",
            "register --from-installer --apo",
            "register --from-installer --apo=",
            "register --from-installer --apo=yes",
            "register --from-installer --apo=on --apo=off",
            "repair --apo=on",
            "offer --json",
            "offer apo",
            "register --from-installer --capture-only",
            "register --capture-only --driver-outcome=0",
            "register --capture-only --run-start=1",
            "unhook --capture-only",
            "remove --capture-only --render-only",
            "repair --render-only",
            "register --render-only",
            "remove --record-id abc",
            "unhook --driver-outcome=0",
            "repair --json",
            "remove --dll",
            "remove --restart-audio --dll=x",
            "--version --json",
            "--version extra",
        ] {
            let result = line(bad);
            assert!(result.is_err(), "{bad:?} was accepted: {result:?}");
        }
    }

    #[test]
    fn run_starts_are_decimal_filetimes_only() {
        assert_eq!(
            parse_run_start("133000000000000000"),
            Ok(133_000_000_000_000_000)
        );
        assert_eq!(parse_run_start(" 42 "), Ok(42));
        for bad in [
            "",
            " ",
            "-1",
            "+1",
            "0x10",
            "1e5",
            "12 34",
            "18446744073709551616",
            "123456789012345678901",
            "abc",
        ] {
            assert!(parse_run_start(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn record_ids_are_lenient_bounded_hex_and_hyphen() {
        assert_eq!(parse_record_id("ABC-123"), Ok("ABC-123".into()));
        assert_eq!(parse_record_id("{abc-123}"), Ok("abc-123".into()));
        assert!(parse_record_id("").is_err());
        assert!(parse_record_id(&"a".repeat(65)).is_err());
        assert!(parse_record_id(&"a".repeat(64)).is_ok());
        assert!(parse_record_id("a/b").is_err());
        assert!(parse_record_id("абв").is_err());
        assert!(parse_record_id("a b").is_err());
    }

    #[test]
    fn driver_outcomes_map_to_working_and_present() {
        assert!(!DriverOutcome::NotRun.is_working());
        for code in [0, 30, 2] {
            assert!(DriverOutcome::Code(code).is_working(), "{code}");
            assert!(!DriverOutcome::Code(code).is_fxsound_present());
        }
        for code in [3, 5] {
            assert!(DriverOutcome::Code(code).is_fxsound_present(), "{code}");
            assert!(!DriverOutcome::Code(code).is_working(), "{code}");
        }
        for code in [6, 20, 1, 99] {
            assert!(!DriverOutcome::Code(code).is_working(), "{code}");
            assert!(!DriverOutcome::Code(code).is_fxsound_present(), "{code}");
        }
    }
}
