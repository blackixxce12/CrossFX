//! The foreign-devnode tool of CI's leg T-C6 (driver design rev 2 §6.3, R29; rev 3's W2 row): a
//! driverless devnode of the FxSound driver's hardware id that CrossFX did not create, so that the
//! leg can show the helper treats it as another program's — `plan` exits 6, `install` changes
//! nothing, `remove` leaves it.
//!
//! - `foreign-devnode create <record file>` refuses unless `GITHUB_ACTIONS` is `true` and
//!   `RUNNER_ENVIRONMENT` is `github-hosted`, FxSound's UpgradeCode is registered nowhere, no
//!   program named `FxSound.exe` runs and no FXVAD or DFX devnode exists, present or not
//!   (`crossfx_driver_setup::ci::foreign_devnode_guard`). It then makes one element of the Media
//!   class with a generated id, writes its instance id to the record file (which must not exist
//!   yet) before anything is registered, and registers it with the driver's one hardware id — the
//!   helper's own E2 calls, and no driver is installed on it.
//! - `foreign-devnode remove <record file>` removes only the instance that file names, and only
//!   while it is still that tool's devnode: the same instance, no driver, no CrossFX tag, the one
//!   hardware id (`ci::removable_foreign_devnode`), with `DiUninstallDevice`; then the record file
//!   goes.
//!
//! CI-only: built by `ci.yml`'s `windows-driver-legs` job alone, with the cargo feature
//! `ci-foreign-devnode`, into `target-ci`; refused under `CROSSFX_RELEASE_BUILD=1` (the build
//! script), never packed, never uploaded. T-R7's rules cover it as they cover the helper.

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    match tool::run(&std::env::args().skip(1).collect::<Vec<_>>()) {
        Ok(line) => {
            println!("{line}");
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("foreign-devnode: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("foreign-devnode runs on Windows only");
    std::process::exit(1);
}

#[cfg(windows)]
mod tool {
    use std::path::Path;

    use crossfx_driver_setup::ci::{self, ToolFacts};
    use crossfx_driver_setup::os::Os as _;
    use crossfx_driver_setup::win::{self, WindowsOs};

    const USAGE: &str =
        "usage: foreign-devnode create <record file>\n       foreign-devnode remove <record file>";

    pub fn run(args: &[String]) -> Result<String, String> {
        let [verb, record] = args else {
            return Err(USAGE.into());
        };
        crossfx_hardening::dll::restrict_dll_search().map_err(|refusal| refusal.to_string())?;
        win::non_interactive();
        ci::hosted_runner(
            std::env::var("GITHUB_ACTIONS").ok().as_deref(),
            std::env::var("RUNNER_ENVIRONMENT").ok().as_deref(),
        )?;
        let _apartment = win::Apartment::enter();
        let mut os = WindowsOs::new();
        let record = Path::new(record);
        match verb.as_str() {
            "create" => create(&mut os, record),
            "remove" => remove(&mut os, record),
            _ => Err(USAGE.into()),
        }
    }

    fn create(os: &mut WindowsOs, record: &Path) -> Result<String, String> {
        if record.exists() {
            return Err(format!(
                "{} exists: one devnode per record file",
                record.display()
            ));
        }
        let facts = ToolFacts {
            github_actions: std::env::var("GITHUB_ACTIONS").ok(),
            runner_environment: std::env::var("RUNNER_ENVIRONMENT").ok(),
            fxsound_product: os.fxsound_product(),
            fxsound_process: os.fxsound_process(),
            devnodes: os
                .devnodes()
                .map_err(|e| format!("the devnodes could not be read: {e}"))?,
        };
        ci::foreign_devnode_guard(&facts)?;
        let instance = os
            .create_element(None)
            .map_err(|e| format!("the element could not be made: {e}"))?;
        // Write-ahead: the instance id is on disk before the devnode exists.
        if let Err(error) = std::fs::write(record, format!("{instance}\n")) {
            os.discard_element();
            return Err(format!(
                "{} could not be written: {error}",
                record.display()
            ));
        }
        os.register_element()
            .map_err(|e| format!("{instance} could not be registered: {e}"))?;
        Ok(format!(
            "created {instance} (no driver), recorded in {}",
            record.display()
        ))
    }

    fn remove(os: &mut WindowsOs, record: &Path) -> Result<String, String> {
        let text = std::fs::read_to_string(record)
            .map_err(|e| format!("{} could not be read: {e}", record.display()))?;
        let created = text.trim();
        if created.is_empty() || created.lines().count() != 1 {
            return Err(format!("{} names no single instance", record.display()));
        }
        let Some(devnode) = os
            .devnode(created)
            .map_err(|e| format!("{created} could not be read: {e}"))?
        else {
            std::fs::remove_file(record)
                .map_err(|e| format!("{} could not be deleted: {e}", record.display()))?;
            return Ok(format!("{created} is gone already"));
        };
        ci::removable_foreign_devnode(created, &devnode)?;
        let reboot = os
            .uninstall_device(created)
            .map_err(|e| format!("{created} could not be removed: {e}"))?;
        std::fs::remove_file(record)
            .map_err(|e| format!("{} could not be deleted: {e}", record.display()))?;
        Ok(format!(
            "removed {created}{}",
            if reboot {
                " (Windows asks for a restart)"
            } else {
                ""
            }
        ))
    }
}
