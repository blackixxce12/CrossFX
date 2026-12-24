//! `crossfx-apo-setup.exe`: the elevated helper of CrossFX's Windows 11 APO mode (design rev 4
//! R4-D36, R4-D41, R4-D43; review corrections SEC-2…SEC-19).
//!
//! - [`cli`]: the verb and its few switches — no argument names a DLL, path, CLSID, key or
//!   endpoint; `--dll` is rejected explicitly (exit 10);
//! - [`decide`]: the pure eligibility (EFX only, copy bound, combined-Bluetooth exclusion,
//!   `Disable_SysFx` fallback, effect pack, modes rules), the `register --from-installer` table
//!   and the removal reference scan;
//! - [`engine`]: `plan`/`status` (one JSON model, read only, never reads the admin-only journal
//!   value, no elevation) and the two-phase `register`, `repair`, `remove`, `unhook` flows on
//!   [`os::Os`], with the write-ahead journal, CAS restore, rollback by run id, SEC-10 DLL
//!   finalization and the D18 Audiosrv restart rule;
//! - [`offer`]: what the installers may offer on this computer (the read-only verb `offer`);
//! - [`win`]: the real Windows calls (never called by tests); [`os`]: the trait and its data;
//! - `fake` and `tests`: the in-memory system and the fault-injection tests.
//!
//! The actionable set is compiled in: the CLSID, context GUID, property keys, mode GUIDs, DLL
//! path (`<ProgramFiles>\CrossFX\crossfx_apo.dll`, Program Files by the known-folder API), journal
//! and state keys, COM values and SDDLs are constants of `crossfx_core::apo` and this crate.
//! Windows only: on every other target this library is empty and the binary says so and exits 1.

#![cfg_attr(not(windows), allow(rustdoc::broken_intra_doc_links))]
#![cfg(windows)]
#![deny(unsafe_code)]

pub mod capture;
pub mod cli;
pub mod decide;
pub mod engine;
pub mod exit;
pub mod offer;
pub mod offers;
pub mod os;
pub mod settings;
pub mod win;

#[cfg(test)]
mod fake;
#[cfg(test)]
mod settings_tests;
#[cfg(test)]
mod tests;

use std::io::Write as _;
use std::process::ExitCode;
use std::time::Duration;

use crossfx_hardening::deadline::{Deadline, Watchdog};

use crate::cli::Command;
use crate::engine::Options;
use crate::exit::Exit;

/// The watchdog's margin over the run's step-checked deadline.
const WATCHDOG_MARGIN: Duration = Duration::from_secs(10);

/// The time the question what the installers may offer has: `offer`'s whole time limit, and the
/// `.msi`'s wait for the same answer.
pub const OFFER_LIMIT: Duration = Duration::from_secs(20);

/// The watchdog's line, written without the stdout lock before `TerminateProcess`.
const WATCHDOG_LINE: &str =
    "the time limit was reached inside a system call; the next run finishes or undoes it";

fn print(lines: &[String]) {
    let mut out = std::io::stdout().lock();
    for line in lines {
        let _ = writeln!(out, "{line}");
    }
    let _ = out.flush();
}

fn options_of(command: &Command) -> Option<Options> {
    match command {
        Command::Register {
            from_installer,
            driver_outcome,
            run_start,
            record_id,
            restart_audio,
            no_restart,
            capture_only,
            apo,
        } => Some(Options {
            from_installer: *from_installer,
            driver_outcome: *driver_outcome,
            run_start: *run_start,
            apo: *apo,
            record_id: record_id.clone(),
            restart_audio: *restart_audio,
            no_restart: *no_restart,
            capture_only: *capture_only,
            apo_default_on: decide::APO_DEFAULT_ON,
            ..Options::default()
        }),
        Command::Repair {
            record_id,
            restart_audio,
            no_restart,
            capture_only,
            setup,
        } => Some(Options {
            setup: *setup,
            record_id: record_id.clone(),
            restart_audio: *restart_audio,
            no_restart: *no_restart,
            capture_only: *capture_only,
            apo_default_on: decide::APO_DEFAULT_ON,
            ..Options::default()
        }),
        Command::Remove {
            restart_audio,
            no_restart,
            capture_only,
            render_only,
        } => Some(Options {
            restart_audio: *restart_audio,
            no_restart: *no_restart,
            capture_only: *capture_only,
            render_only: *render_only,
            apo_default_on: decide::APO_DEFAULT_ON,
            ..Options::default()
        }),
        Command::Unhook {
            record_id,
            restart_audio,
            no_restart,
        } => Some(Options {
            record_id: record_id.clone(),
            restart_audio: *restart_audio,
            no_restart: *no_restart,
            apo_default_on: decide::APO_DEFAULT_ON,
            ..Options::default()
        }),
        _ => None,
    }
}

fn run(command: Command, os: &mut win::WindowsOs) -> ExitCode {
    match command {
        Command::Version => {
            print(&[format!("crossfx-apo-setup {}", env!("CARGO_PKG_VERSION"))]);
            ExitCode::from(Exit::Changed.code())
        }
        Command::Plan { json } | Command::Status { json } => match engine::plan(os) {
            Ok(document) => {
                if json {
                    match serde_json::to_string_pretty(&document) {
                        Ok(text) => print(&[text]),
                        Err(error) => {
                            eprintln!("crossfx-apo-setup: cannot encode the plan: {error}");
                            return ExitCode::from(Exit::Failed.code());
                        }
                    }
                } else {
                    print(&engine::plan_text(&document));
                }
                ExitCode::from(Exit::Changed.code())
            }
            Err(error) => {
                eprintln!("crossfx-apo-setup: plan read failed: {error}");
                ExitCode::from(Exit::Failed.code())
            }
        },
        Command::Offer => {
            // The installer's page waits for the answer.
            let watchdog = Watchdog::arm(OFFER_LIMIT, || {
                win::emergency_line("the time limit was reached inside a system call");
                win::terminate_now(u32::from(Exit::TimeLimit.code()));
            });
            let answer = offer::apo_offer_here();
            watchdog.disarm();
            match answer {
                Ok(offer) => {
                    print(&[format!(
                        "crossfx-apo-setup {}: what the installer may offer",
                        env!("CARGO_PKG_VERSION")
                    )]);
                    print(&offer.lines());
                    ExitCode::from(Exit::Changed.code())
                }
                Err(error) => {
                    eprintln!("crossfx-apo-setup: this computer could not be checked: {error}");
                    ExitCode::from(Exit::Failed.code())
                }
            }
        }
        Command::Finalize => {
            let deadline = Deadline::starting_now(engine::RUN_LIMIT);
            let watchdog = Watchdog::arm(engine::RUN_LIMIT + WATCHDOG_MARGIN, || {
                win::emergency_line(WATCHDOG_LINE);
                win::terminate_now(u32::from(Exit::TimeLimit.code()));
            });
            let report = engine::finalize(os, &deadline);
            watchdog.disarm();
            print(&report.lines);
            ExitCode::from(report.exit.code())
        }
        mutating => {
            if matches!(mutating, Command::TaskC) {
                let deadline = Deadline::starting_now(engine::RUN_LIMIT);
                let watchdog = Watchdog::arm(engine::RUN_LIMIT + WATCHDOG_MARGIN, || {
                    win::emergency_line(WATCHDOG_LINE);
                    win::terminate_now(u32::from(Exit::TimeLimit.code()));
                });
                let report = engine::task_c(os, &deadline);
                watchdog.disarm();
                print(&report.lines);
                return ExitCode::from(report.exit.code());
            }
            let Some(options) = options_of(&mutating) else {
                eprintln!("crossfx-apo-setup: unexpected command");
                return ExitCode::from(Exit::Refused.code());
            };
            let deadline = Deadline::starting_now(engine::RUN_LIMIT);
            let watchdog = Watchdog::arm(engine::RUN_LIMIT + WATCHDOG_MARGIN, || {
                win::emergency_line(WATCHDOG_LINE);
                win::terminate_now(u32::from(Exit::TimeLimit.code()));
            });
            let report = match &mutating {
                Command::Register { .. } => engine::register(os, &deadline, &options),
                Command::Repair { .. } => engine::repair(os, &deadline, &options),
                Command::Remove { .. } => engine::remove(os, &deadline, &options),
                Command::Unhook { .. } => engine::unhook(os, &deadline, &options),
                _ => unreachable!("only mutating verbs reach here"),
            };
            watchdog.disarm();
            print(&report.lines);
            ExitCode::from(report.exit.code())
        }
    }
}

/// The program: the DLL search restricted first (`SetDefaultDllDirectories`, before any
/// delay-loaded import), then the verb.
pub fn main_entry() -> ExitCode {
    if let Err(refusal) = crossfx_hardening::dll::restrict_dll_search() {
        eprintln!("crossfx-apo-setup: {refusal}");
        return ExitCode::from(Exit::of_refusal(&refusal).code());
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = match cli::parse(&args) {
        Ok(command) => command,
        Err(error) => {
            eprintln!("crossfx-apo-setup: {error}\n{}", cli::USAGE);
            return ExitCode::from(Exit::Refused.code());
        }
    };
    if !command.is_mutating() {
        // `plan`/`status`/`offer` never need COM (they read the registry only) and no elevation/place.
        let mut os = win::WindowsOs::new();
        return run(command, &mut os);
    }
    let _apartment = win::Apartment::enter();
    let mut os = win::WindowsOs::new();
    run(command, &mut os)
}
