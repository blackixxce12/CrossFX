//! `crossfx-driver-setup.exe`, the elevated helper CrossFX's Windows installers run to install and
//! remove FxSound LLC's unmodified driver, "FxSound Audio Enhancer" (`fxvad`) (driver design rev 3
//! §3.2, §3.3; rev 2 §3.2, §3.3).
//!
//! - [`facts`]: what it reads — the FxSound-installed check (product half and process half), the
//!   native machine, every FxSound or DFX devnode, the staged packages, CrossFX's record;
//! - [`decide`]: the decision tables of `install` (rows 1–11) and `remove` (R1–R4), pure;
//! - [`engine`]: the verbs — `plan`, `install` (one transaction E0–E6, its undo and the recovery of
//!   an interrupted run), `remove`, `forget`, `rollback --record-id` — against the [`os::Os`] trait;
//! - [`cable_names`]: `cable-names`, the names of VB-Audio's virtual cable, apart from the rest;
//! - [`package`]: the compiled-in hashes from `manifest.toml` and the check of the files beside it;
//! - [`win`]: the real system calls; the tests use a fake instead, so nothing in a test suite
//!   touches the devices, the driver store or `HKLM`.
//!
//! The actionable set is compiled in: the hardware id, the package's names and hashes, the record's
//! key, the tag's keys and FxSound's UpgradeCode are `crossfx_core::fxvad`'s and `package`'s
//! constants; no argument names an INF, a device or a key. It never touches the original FxSound's
//! places, never writes `MMDevices`, the FxSound endpoint's `FxProperties`, `HKLM\Software\DFX` or a
//! power override, and never uses `INSTALLFLAG_FORCE`, `UpdateDriverForPlugAndPlayDevices`,
//! `DiUninstallDriver`, `SUOI_FORCEDELETE`, `DIURFLAG_*` or `SetupDiRemoveDevice` (rev 2 §3.2.1;
//! T-R7 greps for them).
//!
//! Written from Microsoft's API documentation only: no code or comment is taken from devcon or from
//! FxSound's `DfxInstall.cpp` (rev 2 §3.2.1).
//!
//! Windows only: on every other target this library is empty.

#![cfg_attr(not(windows), allow(rustdoc::broken_intra_doc_links))]
#![cfg(windows)]
#![deny(unsafe_code)]

pub mod cable_names;
pub mod ci;
pub mod cli;
pub mod decide;
pub mod defaults;
pub mod engine;
pub mod exit;
pub mod facts;
pub mod json;
pub mod os;
pub mod package;
pub mod sha256;
pub mod win;
mod win_defaults;

#[cfg(test)]
mod fake;
#[cfg(test)]
mod tests;

use std::io::Write as _;
use std::process::ExitCode;
use std::time::Duration;

use crossfx_hardening::deadline::{Deadline, Watchdog};

use crate::cli::Command;
use crate::engine::Options;
use crate::exit::Exit;

/// `CrossFX <version>`: what the record's `InstalledBy` and the tag's pid 3 say.
#[must_use]
pub fn crossfx_version() -> String {
    format!("CrossFX {}", env!("CARGO_PKG_VERSION"))
}

/// The margin the watchdog leaves the step checks: a call that hangs past it is cut off.
const WATCHDOG_MARGIN: Duration = Duration::from_secs(10);

/// The watchdog's line. It is written without the stdout lock, and the process then ends with
/// `TerminateProcess`, never `std::process::exit` (whose `ExitProcess` runs every DLL's detach
/// under the loader lock and could hang on the stuck call itself).
const WATCHDOG_LINE: &str =
    "the time limit was reached inside a system call; the next run finishes or undoes it";

fn print(lines: &[String]) {
    let mut out = std::io::stdout().lock();
    for line in lines {
        let _ = writeln!(out, "{line}");
    }
    let _ = out.flush();
}

fn exit(code: Exit) -> ExitCode {
    ExitCode::from(code.code())
}

/// The program: the DLL search restricted first, then the verb.
pub fn main_entry() -> ExitCode {
    if let Err(refusal) = crossfx_hardening::dll::restrict_dll_search() {
        eprintln!("crossfx-driver-setup: {refusal}");
        return exit(Exit::Refused);
    }
    win::non_interactive();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // The CI-only flags of this build's features (`ci`); a packaged helper has none, so they stay
    // in `args` and the parser refuses them (T-B4).
    let ci_flags = match ci::take_flags(&mut args, ci::Build::this()) {
        Ok(flags) => flags,
        Err(error) => {
            eprintln!("crossfx-driver-setup: {error}\n{}", cli::USAGE);
            return exit(Exit::Refused);
        }
    };
    let command = match cli::parse(&args) {
        Ok(command) => command,
        Err(error) => {
            eprintln!("crossfx-driver-setup: {error}\n{}", cli::USAGE);
            return exit(Exit::Refused);
        }
    };
    let _apartment = win::Apartment::enter();
    let mut os = win::WindowsOs::new();
    let mut store = win::RecordKey::new();
    let crossfx = crossfx_version();
    match command {
        Command::Version => {
            print(&[version_line(&crossfx)]);
            ExitCode::SUCCESS
        }
        Command::Plan {
            json,
            summary,
            owned_only,
        } => match engine::plan(&mut os, &store, owned_only) {
            Ok((facts, decision)) => {
                if json {
                    print(&[json::plan(&facts, &decision, &crossfx).to_string()]);
                } else {
                    let mut lines = vec![
                        format!("{crossfx}, driver helper ({})", facts::HELPER_ARCH),
                        format!("decision: {:?}", decision.action),
                        format!("steps before it: {:?}", decision.steps),
                        format!(
                            "the version that binds: {}",
                            facts
                                .version_that_binds()
                                .map_or_else(|| "unknown".into(), |v| v.to_string())
                        ),
                    ];
                    // What the setup program's driver page reads (crossfx.iss, PlanValue).
                    lines.extend(json::setup_lines(&facts));
                    print(&lines);
                }
                if summary {
                    exit(decision.summary_exit())
                } else {
                    ExitCode::SUCCESS
                }
            }
            Err(error) => {
                eprintln!("crossfx-driver-setup: {error}");
                exit(Exit::Failed)
            }
        },
        Command::Install {
            owned_only,
            record_id,
            msi_user,
        } => {
            let options = Options {
                owned_only,
                record_id,
                crossfx,
                defaults: msi_user.map_or(defaults::Context::Inno, |user| defaults::Context::Msi {
                    user,
                }),
                // Only a build with `ci-server-accept`, and not under its `--ci-probe` (T-C0).
                server_accept: ci::Build::this().server_accept && !ci_flags.probe,
                ..Options::default()
            };
            // The place is decided here, on the main thread and before the watchdog is armed: the
            // watchdog then only reads the kept verdict (r2), even when a first step hangs before
            // the run's own place check.
            let _ = win::decide_place();
            let deadline = Deadline::starting_now(engine::INSTALL_LIMIT);
            let watchdog = Watchdog::arm(engine::INSTALL_LIMIT + WATCHDOG_MARGIN, || {
                win::emergency_line(WATCHDOG_LINE);
                win::write_outcome_now(u32::from(Exit::TimeLimit.code()));
                win::terminate_now(u32::from(Exit::TimeLimit.code()));
            });
            let report = install(&mut os, &mut store, &deadline, &options, ci_flags);
            watchdog.disarm();
            print(&report.lines);
            exit(report.exit)
        }
        Command::Remove { dry_run } => {
            let options = Options {
                dry_run,
                crossfx,
                ..Options::default()
            };
            removal(&mut os, &mut store, &options, engine::remove)
        }
        Command::Forget => {
            let options = Options {
                crossfx,
                ..Options::default()
            };
            removal(&mut os, &mut store, &options, engine::forget)
        }
        Command::Rollback { record_id } => {
            let options = Options {
                record_id: Some(record_id),
                crossfx,
                ..Options::default()
            };
            removal(&mut os, &mut store, &options, engine::rollback)
        }
        Command::CableNames { lanes, wish } => {
            let watchdog = Watchdog::arm(cable_names::LIMIT + WATCHDOG_MARGIN, || {
                win::emergency_line(WATCHDOG_LINE);
                win::terminate_now(u32::from(Exit::TimeLimit.code()));
            });
            let (lines, code) =
                cable_names::run(&mut os, crossfx_policy::cable::apply_elevated, &lanes, wish);
            watchdog.disarm();
            print(&lines);
            exit(code)
        }
    }
}

/// `--version`'s line: `CrossFX <version>`, and in a CI-only build ([`ci`]) its marker and
/// features after it, so that `build-windows.ps1` never packs such a build (T-B4) and the legs
/// know they run one.
#[cfg(not(any(
    feature = "ci-faults",
    feature = "ci-server-accept",
    feature = "ci-foreign-devnode"
)))]
fn version_line(crossfx: &str) -> String {
    crossfx.to_owned()
}

/// `--version`'s line (above), in a CI-only build.
#[cfg(any(
    feature = "ci-faults",
    feature = "ci-server-accept",
    feature = "ci-foreign-devnode"
))]
fn version_line(crossfx: &str) -> String {
    let features: Vec<&str> = [
        (cfg!(feature = "ci-faults"), "ci-faults"),
        (cfg!(feature = "ci-server-accept"), "ci-server-accept"),
        (cfg!(feature = "ci-foreign-devnode"), "ci-foreign-devnode"),
    ]
    .into_iter()
    .filter_map(|(on, name)| on.then_some(name))
    .collect();
    format!(
        "{crossfx} (CI-only build, never shipped: {} {})",
        ci::MARKER,
        features.join(" ")
    )
}

/// `install` on the real system; with `--ci-fault-after <point>` (the cargo feature `ci-faults`,
/// T-C5), through [`ci::Faulting`], which ends the process right after that point.
fn install(
    os: &mut win::WindowsOs,
    store: &mut win::RecordKey,
    deadline: &Deadline<crossfx_hardening::deadline::SystemClock>,
    options: &Options,
    ci_flags: ci::Flags,
) -> engine::Report {
    #[cfg(feature = "ci-faults")]
    if let Some(point) = ci_flags.fault_after {
        let mut faulting = ci::Faulting::new(os, point, fault_now);
        return engine::install(&mut faulting, store, deadline, options);
    }
    let _ = ci_flags;
    engine::install(os, store, deadline, options)
}

/// T-C5's crash: one line, then `TerminateProcess` with [`ci::FAULT_EXIT`] — no unwinding, no
/// outcome, no record write: what a crash at that point leaves.
#[cfg(feature = "ci-faults")]
fn fault_now(point: ci::FaultPoint) -> ! {
    win::emergency_line(&format!(
        "CI fault injected after {}: the process ends here (exit {})",
        point.name(),
        ci::FAULT_EXIT
    ));
    win::terminate_now(ci::FAULT_EXIT)
}

type Verb = fn(
    &mut win::WindowsOs,
    &mut win::RecordKey,
    &Deadline<crossfx_hardening::deadline::SystemClock>,
    &Options,
) -> engine::Report;

fn removal(
    os: &mut win::WindowsOs,
    store: &mut win::RecordKey,
    options: &Options,
    verb: Verb,
) -> ExitCode {
    let deadline = Deadline::starting_now(engine::REMOVE_LIMIT);
    let watchdog = Watchdog::arm(engine::REMOVE_LIMIT + WATCHDOG_MARGIN, || {
        win::emergency_line(WATCHDOG_LINE);
        win::terminate_now(u32::from(Exit::TimeLimit.code()));
    });
    let report = verb(os, store, &deadline, options);
    watchdog.disarm();
    print(&report.lines);
    exit(report.exit)
}
