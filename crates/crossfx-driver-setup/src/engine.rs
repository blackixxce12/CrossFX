//! The verbs, run against [`Os`] and a [`RecordStore`] (driver design rev 2 §3.2.2–§3.2.5, rev 3
//! §3.2): `plan`, `install` (the transaction E0–E6 with its undo and the recovery of row 3),
//! `remove` and `remove --dry-run`, `forget` and `rollback --record-id`.
//!
//! Every change to the record goes through the hardening crate's write-ahead rule: the intent is
//! written, flushed and read back before the step it announces, so that a run aborted anywhere (the
//! release build aborts on a panic) leaves a record the next run finishes or undoes. The time limit
//! is checked before every step; once it is up the helper changes nothing more and exits 13, and
//! the next run's row 3 takes over.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crossfx_core::fxvad::{
    self, DevnodeStep, PackageEntry, RecordData, RecordState, RegValue, TagData, TagValue,
    filetime_to_iso, found_devnode_line, found_package_line, kept_at_uninstall, previous_line,
    tag_pid,
};
use crossfx_hardening::Refusal;
use crossfx_hardening::deadline::{Clock, Deadline};
use crossfx_hardening::journal::{JournalError, JournalStore, WriteAhead};

use crate::decide::{self, Action, RemovePlan, Step};
use crate::defaults;
use crate::exit::Exit;
use crate::facts::{BoundDriver, DevnodeInfo, Facts, HELPER_ARCH, RemoveFxsound};
use crate::os::{DriverChoice, Os, RecordStore};
use crate::package;

/// The time limit of `install` (rev 2 §3.2.1).
pub const INSTALL_LIMIT: Duration = Duration::from_secs(180);
/// The time limit of `remove`, `forget` and `rollback`.
pub const REMOVE_LIMIT: Duration = Duration::from_secs(120);
/// How long E4 and the removals wait for PnP to go idle.
pub const PNP_IDLE: Duration = Duration::from_secs(60);
/// How long E5 waits for the new devnode's render endpoint.
pub const ENDPOINT_WAIT: Duration = Duration::from_secs(30);

/// What a verb was given beside its name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// `install --owned-only` (upgrades): rows 1–10, never a new devnode.
    pub owned_only: bool,
    /// `install --record-id <guid>`: the `RecordId` a new devnode gets (the `.msi` passes its run's,
    /// so that its rollback action can name it); otherwise a fresh GUID.
    pub record_id: Option<String>,
    /// `remove --dry-run`.
    pub dry_run: bool,
    /// `CrossFX <version>`, for `InstalledBy` and the tag.
    pub crossfx: String,
    /// The pins the package is held to: the compiled-in ones, or a test's.
    pub pins: package::Pins,
    /// Which installer started the helper, for the first defaults (D28): Inno, or the `.msi` with
    /// its `UserSID` (`install --msi-user <SID>`).
    pub defaults: defaults::Context,
    /// The CI-only acceptance of the cargo feature `ci-server-accept` ([`crate::ci`]): E5 takes a
    /// driver bound with problem code 52 or 39 on a server as installed. Only `main` of a build
    /// with that feature sets it; the packaged helper never does (T-B4).
    pub server_accept: bool,
}

/// A verb's result: its exit code and the lines it printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The exit code.
    pub exit: Exit,
    /// Human-readable lines, in order.
    pub lines: Vec<String>,
}

/// A GUID in its braced form, `{xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}`, any case: the only form a
/// caller's `--record-id` may take.
#[must_use]
pub fn is_guid(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 38
        && bytes[0] == b'{'
        && bytes[37] == b'}'
        && bytes[1..37].iter().enumerate().all(|(i, &b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// Two GUIDs are the same, braces and case aside.
fn same_guid(a: &str, b: &str) -> bool {
    let bare = |s: &str| {
        s.trim()
            .trim_start_matches('{')
            .trim_end_matches('}')
            .to_ascii_lowercase()
    };
    !bare(a).is_empty() && bare(a) == bare(b)
}

/// Read the record from `store`.
///
/// # Errors
/// A value could not be read.
pub fn read_record(store: &impl JournalStore) -> Result<Option<RecordData>, JournalError> {
    let mut values = Vec::new();
    for name in fxvad::RECORD_VALUE_NAMES {
        if let Some(value) = store.read(name)? {
            values.push((name, value));
        }
    }
    Ok(RecordData::from_values(|name| {
        values
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.clone())
    }))
}

/// Read every fact `plan` and `install` decide on.
///
/// # Errors
/// A read failed.
pub fn gather(os: &mut impl Os, store: &impl JournalStore) -> Result<Facts, String> {
    let fxsound = crate::facts::FxsoundCheck {
        product: os.fxsound_product(),
        process: os.fxsound_process(),
    };
    let native = os.native_arch();
    let platform = os.platform();
    let devnodes = os.devnodes().map_err(|e| e.to_string())?;
    let staged = os.staged_packages().map_err(|e| e.to_string())?;
    let record = read_record(store).map_err(|e| format!("the record: {e}"))?;
    Ok(Facts {
        fxsound,
        native,
        devnodes,
        staged,
        record,
        platform,
    })
}

/// A store borrowed for one write-ahead record.
struct Borrowed<'a, S>(&'a mut S);

impl<S: JournalStore> JournalStore for Borrowed<'_, S> {
    fn read(&self, name: &str) -> Result<Option<RegValue>, JournalError> {
        self.0.read(name)
    }
    fn write(&mut self, name: &str, value: &RegValue) -> Result<(), JournalError> {
        self.0.write(name, value)
    }
    fn delete(&mut self, name: &str) -> Result<(), JournalError> {
        self.0.delete(name)
    }
    fn flush(&mut self) -> Result<(), JournalError> {
        self.0.flush()
    }
}

/// Why a transaction stopped.
#[derive(Debug)]
enum Stop {
    /// The time is up at this step: no further change, no undo (exit 13).
    TimedOut(String),
    /// A step failed: undo per row.
    Failed(String),
}

/// What this run changed, for its undo.
#[derive(Debug, Default)]
struct Undo {
    /// Packages this run staged (`added = 1`).
    added: Vec<PackageEntry>,
    /// The devnode's instance id, once recorded.
    instance: Option<String>,
    /// How far E2–E4 came.
    step: Option<DevnodeStep>,
}

/// A run of one verb.
struct Run<'a, O, S, C> {
    os: &'a mut O,
    store: &'a mut S,
    deadline: &'a Deadline<C>,
    options: &'a Options,
    lines: Vec<String>,
    /// The image's folder, once E0's preconditions held.
    app_dir: Option<PathBuf>,
    /// E0's preconditions refused the run for its token or its place (not elevated, not the
    /// installed image): such a run writes nothing, not even `FxvadOutcome`.
    refused_before_place: bool,
    /// The marker's value before this run changed it, for a revert when the change fails.
    declined_before: Option<bool>,
}

impl<'a, O: Os, S: RecordStore, C: Clock> Run<'a, O, S, C> {
    fn new(
        os: &'a mut O,
        store: &'a mut S,
        deadline: &'a Deadline<C>,
        options: &'a Options,
    ) -> Self {
        Self {
            os,
            store,
            deadline,
            options,
            lines: Vec::new(),
            app_dir: None,
            refused_before_place: false,
            declined_before: None,
        }
    }

    /// Write the declined marker before an irreversible change, read back that it took, and
    /// remember the value to restore if the change fails. A dry run never calls this. On a
    /// failed write it says why and returns exit 20 with nothing else changed.
    fn set_declined(&mut self, declined: bool, why: &str) -> Result<(), Exit> {
        let was = self.os.fx_vad_declined();
        if was == declined {
            return Ok(());
        }
        match self.os.set_fx_vad_declined(declined) {
            Ok(()) if self.os.fx_vad_declined() == declined => {
                if self.declined_before.is_none() {
                    self.declined_before = Some(was);
                }
                self.say(format!(
                    "the declined marker is set to {} ({why})",
                    u32::from(declined)
                ));
                Ok(())
            }
            Ok(()) => {
                let _ = self.os.set_fx_vad_declined(was);
                self.say(format!(
                    "the declined marker did not read back as {} ({why}); nothing was changed",
                    u32::from(declined)
                ));
                Err(Exit::Failed)
            }
            Err(error) => {
                if self.os.fx_vad_declined() != was {
                    let _ = self.os.set_fx_vad_declined(was);
                }
                self.say(format!(
                    "the declined marker could not be changed ({why}): {error}; nothing was changed"
                ));
                Err(Exit::Failed)
            }
        }
    }

    /// Put the declined marker back if this run changed it and then failed.
    fn revert_declined(&mut self) {
        let Some(was) = self.declined_before.take() else {
            return;
        };
        if self.os.fx_vad_declined() == was {
            return;
        }
        match self.os.set_fx_vad_declined(was) {
            Ok(()) if self.os.fx_vad_declined() == was => {
                self.say(format!(
                    "the declined marker is restored to {}: the run failed and changed nothing",
                    u32::from(was)
                ));
            }
            Ok(()) => self.say(format!(
                "the declined marker could not be restored to {}: it does not read back",
                u32::from(was)
            )),
            Err(error) => self.say(format!(
                "the declined marker could not be restored to {}: {error}",
                u32::from(was)
            )),
        }
    }

    fn say(&mut self, line: impl Into<String>) {
        self.lines.push(line.into());
    }

    fn report(self, exit: Exit) -> Report {
        let mut lines = self.lines;
        lines.push(format!("exit {exit}"));
        Report { exit, lines }
    }

    /// The time limit, before `step`.
    fn check(&self, step: &str) -> Result<(), Stop> {
        self.deadline
            .check(step)
            .map_err(|t| Stop::TimedOut(t.to_string()))
    }

    /// E0's preconditions, once: elevated, in place, the lock. Every verb takes them before it
    /// reads the facts a change is decided on, and decides again on the facts read under the
    /// lock: two runs (setup and uninstaller, two setups, the `.msi` and Inno) never act on what
    /// the other was changing.
    fn begin(&mut self) -> Result<PathBuf, Exit> {
        if let Some(dir) = &self.app_dir {
            return Ok(dir.clone());
        }
        match self.os.begin_change(self.deadline.remaining()) {
            Ok(image) => {
                let dir = image
                    .parent()
                    .map_or_else(|| image.clone(), Path::to_path_buf);
                self.app_dir = Some(dir.clone());
                Ok(dir)
            }
            Err(refusal) => {
                self.say(format!("refused: {refusal}"));
                if matches!(refusal, Refusal::NotElevated | Refusal::Place(_)) {
                    self.refused_before_place = true;
                }
                Err(Exit::of_refusal(&refusal))
            }
        }
    }

    /// Whether E0's preconditions hold already (the lock is held).
    const fn begun(&self) -> bool {
        self.app_dir.is_some()
    }

    fn facts(&mut self) -> Result<Facts, String> {
        gather(&mut *self.os, &*self.store)
    }

    /// The `RecordVersion` already in the key.
    fn existing_version(&self) -> Option<u32> {
        match self.store.read(fxvad::value::RECORD_VERSION) {
            Ok(Some(RegValue::Dword(v))) => Some(v),
            _ => None,
        }
    }

    /// Write `record`'s values, flushed and read back (the write-ahead rule). A value `record`
    /// lacks is deleted, so that the journal says exactly `record` (a cleared `Previous` or device
    /// fact never lingers from an earlier write); values of names the helper does not know (a
    /// later CrossFX's) stay.
    fn write_record(&mut self, record: &RecordData) -> Result<(), String> {
        let values = record.to_values(self.existing_version());
        WriteAhead::new(Borrowed(&mut *self.store))
            .record_exactly(&values, &fxvad::RECORD_VALUE_NAMES)
            .map_err(|e| format!("the record could not be written: {e}"))
    }

    /// Delete the record (its values, then its key).
    fn delete_record(&mut self) -> Result<(), String> {
        WriteAhead::new(Borrowed(&mut *self.store))
            .forget(&fxvad::RECORD_VALUE_NAMES)
            .and_then(|()| self.store.remove_key())
            .map_err(|e| format!("the record could not be deleted: {e}"))
    }

    /// Delete the record, saying so; whether it went.
    fn drop_record(&mut self, why: &str) -> bool {
        match self.delete_record() {
            Ok(()) => {
                self.say(format!("record deleted: {why}"));
                true
            }
            Err(error) => {
                self.say(error);
                false
            }
        }
    }

    /// The devnode `instance`, re-read.
    fn devnode(&mut self, instance: &str) -> Option<DevnodeInfo> {
        match self.os.devnode(instance) {
            Ok(devnode) => devnode,
            Err(error) => {
                self.say(format!("could not read {instance}: {error}"));
                None
            }
        }
    }

    /// R3's identity check of a package CrossFX added, then its removal without force: the
    /// published INF's bytes are the compiled-in placed INF's, and the catalog in its store folder
    /// is the bundled one. On a mismatch, or while a device uses it, it stays (logged). Whether it
    /// went.
    fn remove_package(&mut self, entry: &PackageEntry) -> bool {
        let name = entry.published_name.clone();
        let published = self.os.published_inf_sha256(&name);
        let catalog = self.os.store_catalog_sha256(&name);
        if matches!(published, Ok(None)) {
            self.say(format!("package {name}: already gone"));
            return true;
        }
        // This build's pin or an earlier release's (pin-history.toml), the entry's recorded hash
        // naming the same pair (R3, pc8).
        let accepted = match (&published, &catalog) {
            (Ok(Some(inf)), Ok(Some(cat))) => {
                self.options
                    .pins
                    .accepts_added(HELPER_ARCH, &entry.inf_sha256, inf, cat)
            }
            _ => false,
        };
        if !accepted {
            self.say(format!(
                "package {name} kept: its bytes are not the bundled package's (the name may now \
                 belong to another package)"
            ));
            return false;
        }
        match self.os.uninstall_package(&name) {
            Ok(()) => {
                self.say(format!("package {name} removed"));
                true
            }
            Err(error) => {
                self.say(format!(
                    "package {name} kept: {error} (a device may still use it)"
                ));
                false
            }
        }
    }

    /// The row-11 undo of the run `record` describes, guided by `DevnodeStep` and the recorded
    /// instance id, never by the tag alone: the devnode (only if the ownership function says it is
    /// CrossFX's, or between E2 and E3 the exact `ROOT\FXVAD` spelling with no driver and no tag),
    /// then every package the run added, verified, then the record. Whether every part went.
    ///
    /// When a part stayed and `keep_if_incomplete` is set, the record stays too, as written (state
    /// `Installing`): the next run's row 3 then retries the undo, which is what exit 21 promises
    /// ("run this setup again to complete the undo"). Without the record that run would find the
    /// tagged device, adopt it (row 4) and repair it, i.e. install the driver again.
    fn undo_install(
        &mut self,
        record: &RecordData,
        element: bool,
        keep_if_incomplete: bool,
    ) -> bool {
        let mut complete = true;
        if element {
            self.os.discard_element();
        }
        // Whatever `DevnodeStep` says: an abort between `DIF_REGISTERDEVICE` and the record's
        // `Registered` leaves a registered devnode under a `Created` record, which the exact
        // spelling, no driver and no tag identify (`decide::undo_may_remove`).
        if let Some(instance) = record.device_instance_id.clone() {
            match self.devnode(&instance) {
                Some(devnode) if decide::undo_may_remove(record, &devnode) => {
                    match self.os.uninstall_device(&instance) {
                        Ok(_) => {
                            let _ = self.os.wait_pnp_idle(PNP_IDLE);
                            self.say(format!("device {instance} removed"));
                        }
                        Err(error) => {
                            self.say(format!("device {instance} could not be removed: {error}"));
                            complete = false;
                        }
                    }
                }
                Some(_) => self.say(format!(
                    "device {instance} is not the one this run created; left untouched"
                )),
                None => self.say(format!("device {instance} is gone already")),
            }
        }
        for entry in record.packages.iter().filter(|p| p.added) {
            // A package still used by a device stays; that is logged, and not an incomplete undo
            // when the device is not CrossFX's.
            if !self.remove_package(entry) {
                complete = false;
            }
        }
        if complete || !keep_if_incomplete {
            if !self.drop_record("the interrupted or failed install was undone") {
                complete = false;
            }
        } else {
            self.say(
                "record kept: the undo did not finish; the next run undoes what stayed (row 3)",
            );
        }
        complete
    }

    /// The packages a run added that its result does not use: removed if verified (rows 7 and 8's
    /// undo, E5's newer store package).
    fn drop_unused(&mut self, added: &[PackageEntry], bound_inf: Option<&str>) -> Vec<String> {
        let mut gone = Vec::new();
        for entry in added {
            if bound_inf.is_some_and(|inf| inf.eq_ignore_ascii_case(&entry.published_name)) {
                continue;
            }
            if self.remove_package(entry) {
                gone.push(entry.published_name.clone());
            }
        }
        gone
    }
}

// ---- plan -----------------------------------------------------------------------------------------

/// `plan`: read-only and unelevated. The facts and the decision (with rows 3, 4 and 10 simulated);
/// `--summary`'s exit is the decision's.
///
/// # Errors
/// A read failed.
pub fn plan(
    os: &mut impl Os,
    store: &impl JournalStore,
    owned_only: bool,
) -> Result<(Facts, decide::Decision), String> {
    let facts = gather(os, store)?;
    let decision = decide::decide(&facts, owned_only);
    Ok((facts, decision))
}

// ---- install ----------------------------------------------------------------------------------------

/// `install` (and `install --owned-only`): the decision table, then one transaction. Writes
/// `FxvadOutcome` and `FxvadOutcomeTime` at the end of every run, whatever the exit (rev 3 §3.2 item
/// 8; T-U27, T-U29): the time is the run's end, never older than its start. A run refused for its
/// token or its place writes nothing at all (the place check's rule: no change from elsewhere).
pub fn install(
    os: &mut impl Os,
    store: &mut impl RecordStore,
    deadline: &Deadline<impl Clock>,
    options: &Options,
) -> Report {
    let start = os.now();
    let mut run = Run::new(os, store, deadline, options);
    let exit = install_run(&mut run);
    if run.refused_before_place {
        run.say("FxvadOutcome is not written: the run was refused before its place was checked");
    } else {
        // A successful install means the user wants the driver again: the declined marker was
        // cleared before the change (or for row 6's current device). A failed run puts back what
        // it cleared, so a decline is never lost by an attempt that changed nothing.
        let success = matches!(exit, Exit::Changed | Exit::RestartNeeded)
            || (exit == Exit::Nothing && run.declined_before.is_some());
        if !success {
            run.revert_declined();
        } else if run.declined_before.is_some() {
            run.say("the driver is installed: the declined marker is cleared");
        }
        let end = run.os.now().max(start);
        if let Err(error) = run.os.write_outcome(u32::from(exit.code()), end) {
            run.say(format!("FxvadOutcome could not be written: {error}"));
        }
    }
    run.report(exit)
}

fn install_run<O: Os, S: RecordStore, C: Clock>(run: &mut Run<'_, O, S, C>) -> Exit {
    if let Some(id) = &run.options.record_id
        && !is_guid(id)
    {
        run.say(format!("--record-id {id:?} is not a GUID"));
        return Exit::Refused;
    }
    let mut done: Vec<Step> = Vec::new();
    for _ in 0..8 {
        let facts = match run.facts() {
            Ok(facts) => facts,
            Err(error) => {
                run.say(format!("the facts could not be read: {error}"));
                return Exit::Failed;
            }
        };
        let first = decide::first(&facts, run.options.owned_only, &done);
        // A decision that changes something is made again under the single-run lock: the facts
        // read before it may be another run's half-done work (pb1/pc1).
        if !matches!(first, Err(Action::Nothing { .. })) && !run.begun() {
            if let Err(exit) = run.begin() {
                return exit;
            }
            continue;
        }
        let step = match first {
            Ok(step) => step,
            Err(Action::Nothing { row, exit, reason }) => {
                run.say(format!("row {row}: {reason}"));
                // `--owned-only` found nothing of CrossFX's (row 11): the setup program's finish
                // page tells this exit 2 from "up to date" by this line (crossfx.iss,
                // DriverOutcome).
                if row == 11 && exit == Exit::Nothing {
                    run.say(format!("setup.action={}", crate::json::SETUP_ACTION_NONE));
                }
                // Row 6: CrossFX's driver is already current (or waits for its restart): an
                // explicit install clears a stale decline even when nothing else changes. Row 11
                // (`--owned-only` with nothing of CrossFX's) leaves the user's decline alone.
                if row == 6 && matches!(exit, Exit::Nothing | Exit::RestartNeeded) {
                    // Clearing a stale marker writes HKLM, and the outcome that follows is
                    // written too: both take E0's guard (elevated, installed image, single-run
                    // lock). A copy elsewhere or a token without elevation still reports the
                    // row's "nothing to do" exit, but writes nothing at all (`begin` already
                    // logged the refusal and marked it before the place check for `install`).
                    // A busy lock is the helper's real time-out and is recorded as one.
                    if !run.begun() {
                        match run.begin() {
                            Ok(_) => {}
                            Err(_) if run.refused_before_place => return exit,
                            Err(refusal) => return refusal,
                        }
                    }
                    if let Err(marker) = run.set_declined(false, "row 6") {
                        return marker;
                    }
                }
                return exit;
            }
            Err(action) => return transaction(run, &facts, &action),
        };
        if let Err(error) = run.check(&format!("{step:?}")) {
            return stopped(run, error);
        }
        let ok = match &step {
            Step::Recover => recover(run, &facts),
            Step::CommitRestart => commit_restart(run, &facts),
            Step::Rebuild { instance } => rebuild(run, &facts, instance),
            Step::DeleteStale => {
                run.say("row 10: the record names no devnode CrossFX owns");
                run.drop_record("stale")
            }
        };
        if !ok {
            return Exit::Failed;
        }
        done.push(step);
    }
    run.say("the table did not settle");
    Exit::Failed
}

fn stopped<O: Os, S: RecordStore, C: Clock>(run: &mut Run<'_, O, S, C>, stop: Stop) -> Exit {
    match stop {
        Stop::TimedOut(at) => {
            run.say(format!(
                "{at}; nothing more is changed, the next run finishes or undoes it"
            ));
            Exit::TimeLimit
        }
        Stop::Failed(why) => {
            run.say(why);
            Exit::Failed
        }
    }
}

/// Row 3: finish or undo an interrupted run.
fn recover<O: Os, S: RecordStore, C: Clock>(run: &mut Run<'_, O, S, C>, facts: &Facts) -> bool {
    let Some(record) = facts.record.clone() else {
        return true;
    };
    match record.state {
        Some(RecordState::Installing) => {
            run.say(format!(
                "row 3: an interrupted install (step {}) is undone",
                record.devnode_step.map_or("none", DevnodeStep::key)
            ));
            // An undo that left something behind still deletes the record, as this is the second
            // try when the run that reported exit 21 kept it; what stayed is logged.
            let _ = run.undo_install(&record, false, false);
            true
        }
        Some(RecordState::Updating) => {
            let instance = record.device_instance_id.clone().unwrap_or_default();
            let devnode = run.devnode(&instance);
            let mut record = record;
            match devnode {
                Some(devnode)
                    if devnode.working()
                        && devnode.ownership(Some(&record.keys())) == fxvad::Ownership::CrossFx =>
                {
                    run.say(format!(
                        "row 3: the interrupted update of {instance} is committed"
                    ));
                    decide::commit_facts(&mut record, &devnode);
                }
                _ => run.say(format!(
                    "row 3: the interrupted update of {instance} did not finish; the device is \
                     left as found"
                )),
            }
            record.state = Some(RecordState::Installed);
            match run.write_record(&record) {
                Ok(()) => true,
                Err(error) => {
                    run.say(error);
                    false
                }
            }
        }
        _ => true,
    }
}

/// Row 4: the record rebuilt from CrossFX's tag.
fn rebuild<O: Os, S: RecordStore, C: Clock>(
    run: &mut Run<'_, O, S, C>,
    facts: &Facts,
    instance: &str,
) -> bool {
    let rebuilt = facts
        .devnodes
        .iter()
        .find(|d| d.instance_id.eq_ignore_ascii_case(instance))
        .and_then(|d| {
            d.tag_data()?.rebuild_record(
                &d.instance_id,
                d.install_date,
                d.driver.as_ref().map(|b| b.inf_path.as_str()),
            )
        });
    let Some(record) = rebuilt else {
        run.say(format!("row 4: {instance}'s tag holds no RecordId"));
        return false;
    };
    run.say(format!(
        "row 4: the record is rebuilt from {instance}'s tag"
    ));
    match run.write_record(&record) {
        Ok(()) => true,
        Err(error) => {
            run.say(error);
            false
        }
    }
}

/// Row 3 after a restart: E6's commit of an install that ended with exit 30, now that its
/// devnode works — `State = Installed`, the live device facts, then the tag's pid 9 (the same
/// FILETIME as `DeviceFirstInstallDate`) and pid 5.
fn commit_restart<O: Os, S: RecordStore, C: Clock>(
    run: &mut Run<'_, O, S, C>,
    facts: &Facts,
) -> bool {
    let (Some(record), Some(devnode)) = (
        facts.record.as_ref(),
        decide::restart_commit_target(facts).cloned(),
    ) else {
        return true;
    };
    let record = decide::committed(record, &devnode);
    let instance = devnode.instance_id.clone();
    run.say(format!(
        "row 3: {instance} works after the restart; its install is committed"
    ));
    if let Err(error) = run.write_record(&record) {
        run.say(error);
        return false;
    }
    write_commit_tag(run, &instance, &record);
    true
}

/// The tag's half of E6's commit: pid 5 (the packages) and pid 9 (the same FILETIME as the
/// record's `DeviceFirstInstallDate`). A failure is logged: the record is the commit.
fn write_commit_tag<O: Os, S: RecordStore, C: Clock>(
    run: &mut Run<'_, O, S, C>,
    instance: &str,
    record: &RecordData,
) {
    let mut properties = vec![(
        tag_pid::PACKAGES,
        TagValue::List(record.packages.iter().map(ToString::to_string).collect()),
    )];
    if let Some(first) = record.device_first_install_date {
        properties.push((tag_pid::FIRST_INSTALL_DATE, TagValue::FileTime(first)));
    }
    if let Err(error) = run.os.write_tag(instance, &properties) {
        run.say(format!(
            "E6: the tag's packages and install date could not be written: {error}"
        ));
    }
}

/// The `FoundBefore` lines of `facts`.
fn found_before(facts: &Facts) -> Vec<String> {
    let devnodes = facts
        .devnodes
        .iter()
        .map(|d| found_devnode_line(&d.instance_id, d.service.as_deref(), d.bound_ver().as_ref()));
    let staged = facts
        .staged
        .iter()
        .filter_map(|p| p.ver.map(|ver| found_package_line(&p.published_name, &ver)));
    devnodes.chain(staged).collect()
}

/// Rows 7, 8 and 11.
fn transaction<O: Os, S: RecordStore, C: Clock>(
    run: &mut Run<'_, O, S, C>,
    facts: &Facts,
    action: &Action,
) -> Exit {
    run.say(format!("row {}: {action:?}", action.row()));
    // What the setup program's finish page says on exit 0 (crossfx.iss, PlanValue).
    if let Some(done) = crate::json::setup_action(action) {
        run.say(format!("setup.action={done}"));
    }
    let app_dir = match run.begin() {
        Ok(dir) => dir,
        Err(exit) => return exit,
    };
    // E0: the package beside the helper, against the compiled-in hashes (exit 12).
    let checked = match package::check(&mut *run.os, &app_dir, HELPER_ARCH, run.options.pins) {
        Ok(checked) => checked,
        Err(problems) => {
            for problem in problems {
                run.say(format!("package refused: {problem}"));
            }
            return Exit::PackageDamaged;
        }
    };
    // An actual install, update or repair means the user wants the driver again: clear a stale
    // decline before the irreversible change. A failed write stops here with everything unchanged;
    // a failed transaction below puts the marker back.
    if let Err(exit) = run.set_declined(false, "install") {
        return exit;
    }
    match action {
        Action::Install { stage } => full_install(run, facts, &checked.inf, *stage),
        Action::Update { instance } => update(run, facts, &checked.inf, instance, true, true),
        Action::Repair { instance, stage } => {
            update(run, facts, &checked.inf, instance, false, *stage)
        }
        Action::Nothing { exit, .. } => *exit,
    }
}

/// E1: stage the bundle; the entry is appended to the record at once.
fn stage<O: Os, S: RecordStore, C: Clock>(
    run: &mut Run<'_, O, S, C>,
    record: &mut RecordData,
    inf: &Path,
    undo: &mut Undo,
) -> Result<(), Stop> {
    run.check("E1")?;
    let staged = run
        .os
        .stage(inf)
        .map_err(|e| Stop::Failed(format!("E1: the package was not staged: {e}")))?;
    let entry = PackageEntry {
        published_name: staged.published_name.clone(),
        inf_sha256: run
            .options
            .pins
            .inf_sha256(HELPER_ARCH)
            .unwrap_or_default()
            .to_owned(),
        added: staged.added,
        version: Facts::bundled()
            .map(|b| b.version.to_string())
            .unwrap_or_default(),
    };
    run.say(format!(
        "E1: {} {}",
        entry.published_name,
        if entry.added {
            "staged"
        } else {
            "was staged already"
        }
    ));
    if entry.added {
        undo.added.push(entry.clone());
    }
    record.packages.push(entry);
    run.write_record(record).map_err(Stop::Failed)
}

/// Row 11, E0b–E6.
fn full_install<O: Os, S: RecordStore, C: Clock>(
    run: &mut Run<'_, O, S, C>,
    facts: &Facts,
    inf: &Path,
    stage_it: bool,
) -> Exit {
    let record_id = run
        .options
        .record_id
        .clone()
        .unwrap_or_else(|| run.os.new_record_id());
    let now = run.os.now();
    let defaults = defaults::at_e0(&mut *run.os, &run.options.defaults);
    for line in &defaults.lines {
        run.say(line.clone());
    }
    let mut record = RecordData::new(&record_id, HELPER_ARCH);
    record.state = Some(RecordState::Installing);
    record.found_before = found_before(facts);
    record.installed_by = Some(run.options.crossfx.clone());
    record.installed_at = Some(filetime_to_iso(now));
    record.defaults_before = Some(defaults.before.clone());
    record.defaults_user.clone_from(&defaults.user);
    record.defaults_restore = Some(defaults.restore);
    let mut undo = Undo::default();
    let result = full_install_steps(run, &mut record, &mut undo, &defaults, inf, stage_it, now);
    match result {
        Ok(exit) => exit,
        Err(Stop::TimedOut(at)) => stopped(run, Stop::TimedOut(at)),
        Err(Stop::Failed(why)) => {
            run.say(why);
            // Undo only what this run created, by the record as it stands now.
            let element = undo.step == Some(DevnodeStep::Created);
            let complete = run.undo_install(&record, element, true);
            if complete {
                Exit::Failed
            } else {
                Exit::RollbackIncomplete
            }
        }
    }
}

fn full_install_steps<O: Os, S: RecordStore, C: Clock>(
    run: &mut Run<'_, O, S, C>,
    record: &mut RecordData,
    undo: &mut Undo,
    e0: &defaults::AtE0,
    inf: &Path,
    stage_it: bool,
    now: u64,
) -> Result<Exit, Stop> {
    // E0b: the write-ahead record, before anything changes on the system.
    run.check("E0b")?;
    run.write_record(record).map_err(Stop::Failed)?;
    // E1.
    if stage_it {
        stage(run, record, inf, undo)?;
    } else {
        run.say("E1 skipped: a staged FxSound package is at least as new as the bundle");
    }
    // E2: the element, its instance id recorded before it is registered.
    run.check("E2")?;
    let instance = run
        .os
        .create_element(Some(inf))
        .map_err(|e| Stop::Failed(format!("E2: the device could not be created: {e}")))?;
    undo.step = Some(DevnodeStep::Created);
    undo.instance = Some(instance.clone());
    record.device_instance_id = Some(instance.clone());
    record.devnode_step = Some(DevnodeStep::Created);
    run.write_record(record).map_err(Stop::Failed)?;
    run.os
        .register_element()
        .map_err(|e| Stop::Failed(format!("E2: {instance} could not be registered: {e}")))?;
    undo.step = Some(DevnodeStep::Registered);
    record.devnode_step = Some(DevnodeStep::Registered);
    run.write_record(record).map_err(Stop::Failed)?;
    run.say(format!("E2: {instance} created"));
    // E3: the tag.
    run.check("E3")?;
    let inf_sha = run.options.pins.inf_sha256(HELPER_ARCH).unwrap_or_default();
    let mut tag = TagData::created(
        &record.record_id,
        &run.options.crossfx,
        now,
        inf_sha,
        HELPER_ARCH,
    );
    tag.packages.clone_from(&record.packages);
    run.os
        .write_tag(&instance, &tag.to_properties())
        .map_err(|e| Stop::Failed(format!("E3: {instance} could not be tagged: {e}")))?;
    undo.step = Some(DevnodeStep::Tagged);
    record.devnode_step = Some(DevnodeStep::Tagged);
    run.write_record(record).map_err(Stop::Failed)?;
    // E4.
    run.check("E4")?;
    let reboot = run
        .os
        .install_driver(&instance, &DriverChoice::BestInStore)
        .map_err(|e| Stop::Failed(format!("E4: the driver could not be installed: {e}")))?;
    if !run.os.wait_pnp_idle(PNP_IDLE) {
        run.say("E4: PnP still had pending installs when the wait ended");
    }
    undo.step = Some(DevnodeStep::Installed);
    record.devnode_step = Some(DevnodeStep::Installed);
    run.write_record(record).map_err(Stop::Failed)?;
    // E5.
    run.check("E5")?;
    let devnode = run
        .devnode(&instance)
        .ok_or_else(|| Stop::Failed(format!("E5: {instance} is not there after E4")))?;
    if reboot {
        // Which package the pending install binds is known only after the restart: nothing is
        // dropped now (the restart's commit, or the uninstall's R3, decides later).
        run.say("E5: Windows asks for a restart; the device starts after it");
    } else {
        verify_new(run, &devnode)?;
        let bound = devnode.driver.as_ref().map(|d| d.inf_path.clone());
        let gone = run.drop_unused(&undo.added, bound.as_deref());
        record
            .packages
            .retain(|p| !gone.contains(&p.published_name));
    }
    // E6: the commit first — State and the live device facts, then the tag's pid 9 and pid 5 —
    // so that an abort in the settle window below leaves a committed install, never one row 3
    // would undo. `DefaultsRestore` keeps E0b's value until the second write.
    run.check("E6")?;
    record.state = Some(if reboot {
        RecordState::RebootPending
    } else {
        RecordState::Installed
    });
    decide::commit_facts(record, &devnode);
    run.write_record(record).map_err(Stop::Failed)?;
    write_commit_tag(run, &instance, record);
    run.say(format!("E6: {instance} installed"));
    // D28: the settle window and the put-back of every role Windows moved to the new endpoint,
    // recorded in a second write-ahead write. Its failure is logged, not undone: the install is
    // committed, and `DefaultsRestore` still says what E0b wrote, so the engine's one-shot puts
    // the roles back.
    let remaining = run.deadline.remaining();
    let after = defaults::after_install(&mut *run.os, e0, &instance, reboot, remaining);
    for line in after.lines {
        run.say(line);
    }
    record.defaults_restore = Some(after.restore);
    record.defaults_moved = after.moved;
    record.defaults_restored = after.restored;
    if let Err(error) = run.write_record(record) {
        run.say(format!("E6, the defaults: {error}"));
    }
    Ok(if reboot {
        Exit::RestartNeeded
    } else {
        Exit::Changed
    })
}

/// E5 for a new devnode: present, started, no problem code, FxSound's `fxvad.inf` bound at least
/// as new as the bundle; and, while the audio services run, a render endpoint within 30 s.
fn verify_new<O: Os, S: RecordStore, C: Clock>(
    run: &mut Run<'_, O, S, C>,
    devnode: &DevnodeInfo,
) -> Result<(), Stop> {
    let instance = &devnode.instance_id;
    let accepted = server_accepted(run, devnode);
    if accepted.is_none() && !devnode.working() {
        return Err(Stop::Failed(format!(
            "E5: {instance} did not start (problem code {})",
            devnode
                .problem
                .map_or_else(|| "none".to_owned(), |c| c.to_string())
        )));
    }
    let driver = devnode.driver.as_ref();
    if !driver.is_some_and(crate::facts::BoundDriver::is_fxsound_fxvad) {
        return Err(Stop::Failed(format!(
            "E5: the driver bound to {instance} is not FxSound's fxvad.inf"
        )));
    }
    let bundle = Facts::bundled();
    if !matches!((devnode.bound_ver(), bundle), (Some(bound), Some(bundle)) if bound >= bundle) {
        return Err(Stop::Failed(format!(
            "E5: the driver bound to {instance} is older than the bundle"
        )));
    }
    if accepted.is_some() {
        // A driver Windows did not load makes no playback endpoint.
        run.say("E5: the endpoint check is skipped: Windows Server did not load the driver");
        return Ok(());
    }
    let services = run.os.platform().audio_services;
    if services == Some(true) {
        if !run.os.wait_render_endpoint(instance, ENDPOINT_WAIT) {
            return Err(Stop::Failed(format!(
                "E5: no playback endpoint of {instance} appeared within 30 s"
            )));
        }
    } else {
        run.say("E5: the audio services do not run; the endpoint check is skipped");
    }
    Ok(())
}

/// The CI-only acceptance (`ci-server-accept`, T-C0's branch A; [`crate::ci::server_accepts`]):
/// asked only when the run has it and the devnode did not start, and logged when it holds. The
/// packaged helper never sets [`Options::server_accept`], so this is always `None` there.
fn server_accepted<O: Os, S: RecordStore, C: Clock>(
    run: &mut Run<'_, O, S, C>,
    devnode: &DevnodeInfo,
) -> Option<u32> {
    if !run.options.server_accept || devnode.working() {
        return None;
    }
    let platform = run.os.platform();
    let problem = crate::ci::server_accepts(true, &platform, devnode)?;
    run.say(format!(
        "E5: {} is bound with problem code {problem}; on Windows Server the CI-only build takes \
         that as installed (ci-server-accept)",
        devnode.instance_id
    ));
    Some(problem)
}

/// Rows 7 (`update`) and 8 (repair) on CrossFX's devnode.
fn update<O: Os, S: RecordStore, C: Clock>(
    run: &mut Run<'_, O, S, C>,
    facts: &Facts,
    inf: &Path,
    instance: &str,
    targeted: bool,
    stage_it: bool,
) -> Exit {
    let Some(mut record) = facts.record.clone() else {
        run.say("no record for CrossFX's device");
        return Exit::Failed;
    };
    let Some(before) = facts
        .devnodes
        .iter()
        .find(|d| d.instance_id.eq_ignore_ascii_case(instance))
        .cloned()
    else {
        run.say(format!("{instance} is not there"));
        return Exit::Failed;
    };
    let mut undo = Undo::default();
    let result = update_steps(
        run,
        facts,
        &mut record,
        &mut undo,
        &before,
        inf,
        targeted,
        stage_it,
    );
    match result {
        Ok(exit) => exit,
        Err(Stop::TimedOut(at)) => stopped(run, Stop::TimedOut(at)),
        Err(Stop::Failed(why)) => {
            run.say(why);
            let mut complete = true;
            // `DiRollbackDriver` installs the device's saved backup driver, not "this run's
            // undo": it is called only when the bound driver changed since the run began (E4 ran
            // and bound something else), never for a failure at E0b, E1 or a refused E4, where
            // the device still runs the driver it had (pc3).
            let mut live = run.devnode(instance);
            let changed = live
                .as_ref()
                .is_some_and(|d| !same_driver(d.driver.as_ref(), before.driver.as_ref()));
            if targeted && before.driver.is_some() && changed {
                match run.os.rollback_driver(instance) {
                    Ok(_) => run.say(format!("{instance}: the previous driver is back")),
                    Err(error) => {
                        run.say(format!(
                            "{instance}: the previous driver could not be put back: {error}"
                        ));
                        complete = false;
                    }
                }
                live = run.devnode(instance);
            } else if targeted {
                run.say(format!(
                    "{instance}: the driver bound before the run is still bound; nothing to roll back"
                ));
            }
            let bound = live
                .as_ref()
                .and_then(|d| d.driver.as_ref().map(|b| b.inf_path.clone()));
            let gone = run.drop_unused(&undo.added, bound.as_deref());
            record
                .packages
                .retain(|p| !gone.contains(&p.published_name));
            if undo.added.iter().any(|p| !gone.contains(&p.published_name)) {
                complete = false;
            }
            record.state = Some(RecordState::Installed);
            if let Some(live) = &live {
                decide::commit_facts(&mut record, live);
            }
            if let Err(error) = run.write_record(&record) {
                run.say(error);
                complete = false;
            }
            if complete {
                Exit::Failed
            } else {
                Exit::RollbackIncomplete
            }
        }
    }
}

/// The same bound driver: the published INF (any case) and its (date, version); no driver on
/// either side is the same only as no driver on the other.
fn same_driver(a: Option<&BoundDriver>, b: Option<&BoundDriver>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.inf_path.eq_ignore_ascii_case(&b.inf_path) && a.ver == b.ver,
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn update_steps<O: Os, S: RecordStore, C: Clock>(
    run: &mut Run<'_, O, S, C>,
    facts: &Facts,
    record: &mut RecordData,
    undo: &mut Undo,
    before: &DevnodeInfo,
    inf: &Path,
    targeted: bool,
    stage_it: bool,
) -> Result<Exit, Stop> {
    let instance = before.instance_id.clone();
    // E0b: Updating, the same RecordId, the driver bound before.
    run.check("E0b")?;
    record.state = Some(RecordState::Updating);
    record.previous = before
        .driver
        .as_ref()
        .map(|d| previous_line(&d.inf_path, d.ver.as_ref()));
    record.found_before = found_before(facts);
    run.write_record(record).map_err(Stop::Failed)?;
    if targeted || stage_it {
        stage(run, record, inf, undo)?;
    }
    // E4.
    run.check("E4")?;
    let choice = if targeted {
        DriverChoice::Bundled(inf.to_path_buf())
    } else {
        DriverChoice::BestInStore
    };
    let reboot = run
        .os
        .install_driver(&instance, &choice)
        .map_err(|e| Stop::Failed(format!("E4: the driver could not be installed: {e}")))?;
    if !run.os.wait_pnp_idle(PNP_IDLE) {
        run.say("E4: PnP still had pending installs when the wait ended");
    }
    // E5, the existing-devnode rules: the bound driver at least the bundle (row 7) or the problem
    // code gone (row 8); the endpoint check logged and never fatal.
    run.check("E5")?;
    let after = run
        .devnode(&instance)
        .ok_or_else(|| Stop::Failed(format!("E5: {instance} is not there after E4")))?;
    if !reboot {
        if targeted {
            let bundle = Facts::bundled();
            if !matches!((after.bound_ver(), bundle), (Some(b), Some(bundle)) if b >= bundle) {
                return Err(Stop::Failed(format!(
                    "E5: {instance} is not on the bundle after the update"
                )));
            }
        } else if after.problem.is_some() && server_accepted(run, &after).is_none() {
            return Err(Stop::Failed(format!(
                "E5: {instance} still has problem code {}",
                after.problem.unwrap_or_default()
            )));
        }
        if !after.render_endpoint {
            run.say(format!(
                "E5: no playback endpoint of {instance} is listed (not fatal)"
            ));
        }
        // Only once the binding is known: with a restart pending it is not (pc6).
        let bound = after.driver.as_ref().map(|d| d.inf_path.clone());
        let gone = run.drop_unused(&undo.added, bound.as_deref());
        record
            .packages
            .retain(|p| !gone.contains(&p.published_name));
    }
    // E6.
    run.check("E6")?;
    record.state = Some(if reboot {
        RecordState::RebootPending
    } else {
        RecordState::Installed
    });
    decide::commit_facts(record, &after);
    run.write_record(record).map_err(Stop::Failed)?;
    write_commit_tag(run, &instance, record);
    run.say(format!(
        "E6: {instance} {}",
        if targeted { "updated" } else { "repaired" }
    ));
    Ok(if reboot {
        Exit::RestartNeeded
    } else {
        Exit::Changed
    })
}

// ---- remove, forget ------------------------------------------------------------------------------

/// `remove` and `remove --dry-run` (rev 2 §3.2.5, rev 3 §3.2 item 1): R1 first, then R1b–R4. Never
/// reads the package files.
pub fn remove(
    os: &mut impl Os,
    store: &mut impl RecordStore,
    deadline: &Deadline<impl Clock>,
    options: &Options,
) -> Report {
    let mut run = Run::new(os, store, deadline, options);
    let exit = remove_run(&mut run);
    // A removal of CrossFX's device is a user's choice: remember it so an upgrade does not bring
    // the driver back automatically and CrossFX does not offer it again. The marker was written
    // before the removal started; a run that did not remove the device puts the old value back. A
    // dry run changes nothing, and `forget` keeps the device.
    if !options.dry_run && !matches!(exit, Exit::Changed | Exit::RestartNeeded) {
        run.revert_declined();
    }
    run.report(exit)
}

/// What a verb read: the facts, or the run's end.
fn read_facts<O: Os, S: RecordStore, C: Clock>(run: &mut Run<'_, O, S, C>) -> Result<Facts, Exit> {
    run.facts().map_err(|error| {
        run.say(format!("the facts could not be read: {error}"));
        Exit::Failed
    })
}

fn remove_run<O: Os, S: RecordStore, C: Clock>(run: &mut Run<'_, O, S, C>) -> Exit {
    let dry = run.options.dry_run;
    let mut recovered = false;
    for _ in 0..6 {
        let facts = match read_facts(run) {
            Ok(facts) => facts,
            Err(exit) => return exit,
        };
        let plan = decide::decide_remove(&facts);
        // A change is decided again on the facts read under the single-run lock (pb1/pc1).
        if !dry && !run.begun() && plan.changes(facts.record.is_some()) {
            if let Err(exit) = run.begin() {
                if matches!(plan, RemovePlan::FxsoundInstalled { .. }) {
                    run.say("R1: the original FxSound is installed; nothing is changed");
                    return Exit::FxsoundInstalled;
                }
                return exit;
            }
            continue;
        }
        // R2d: a CrossFX that runs where nobody is at the keyboard (another user's session)
        // plays through the device; neither a removal nor its dry run touches it, and the app
        // must not offer a removal there. R2b stays the dry run's shared-driver answer (exit 4).
        if let RemovePlan::Remove { shared, owned, .. } = &plan {
            if owned.is_some() && run.os.crossfx_unattended() {
                run.say(
                    "R2d: CrossFX runs in a session nobody is at (another user's, perhaps); \
                     its device stays: forget keeps it",
                );
                return Exit::Unattended;
            }
            if dry {
                if *shared {
                    run.say(
                        "R2b: another installer has installed a driver on CrossFX's device since",
                    );
                }
                return plan_exit(*shared);
            }
            // The marker goes in before any irreversible step, read back, and is restored by
            // remove() if the run does not finish the removal.
            if let Err(exit) = run.set_declined(true, "remove") {
                return exit;
            }
        }
        match plan {
            RemovePlan::FxsoundInstalled { owned, keep_record } => {
                if let Some(instance) = owned {
                    run.say(format!(
                        "R1: the original FxSound is installed; CrossFX's device {instance} \
                         stays, with its tag, for a later CrossFX to remove once FxSound is gone"
                    ));
                    // The uninstaller names that device (crossfx.iss, PlanValue).
                    run.say(format!("setup.kept={instance}"));
                } else {
                    run.say(
                        "R1: the original FxSound is installed; nothing is changed on the system",
                    );
                }
                if !dry && facts.record.is_some() {
                    if keep_record {
                        run.say(
                            "R1: the record stays: it describes an install that was interrupted or \
                             waits for a restart, and is the only evidence of that device",
                        );
                    } else if run.begun() {
                        run.drop_record("R1");
                    }
                }
                return Exit::FxsoundInstalled;
            }
            RemovePlan::FxsoundRunning => {
                run.say(
                    "a program named FxSound.exe is running, but no FxSound product is \
                     registered: close it and retry; nothing changed, the record and the device \
                     stay",
                );
                return Exit::FxsoundRunning;
            }
            RemovePlan::WrongArch => return Exit::WrongArch,
            RemovePlan::NothingOfCrossfx => {
                if recovered {
                    return Exit::Changed;
                }
                run.say("R2: nothing of CrossFX's is installed");
                return Exit::Nothing;
            }
            RemovePlan::Remove { recover: true, .. } => {
                if let Err(stop) = run.check("row 3") {
                    return stopped(run, stop);
                }
                if !recover(run, &facts) {
                    return Exit::Failed;
                }
                recovered = true;
            }
            RemovePlan::Remove { commit: true, .. } => {
                if !commit_restart(run, &facts) {
                    return Exit::Failed;
                }
            }
            RemovePlan::Remove {
                rebuild: Some(instance),
                ..
            } => {
                if !rebuild(run, &facts, &instance) {
                    return Exit::Failed;
                }
            }
            RemovePlan::Remove { owned, .. } => return remove_owned(run, &facts, owned.as_deref()),
        }
    }
    run.say("the remove table did not settle");
    Exit::Failed
}

/// R2a–R4 on facts read under the lock, the record as they hold it.
fn remove_owned<O: Os, S: RecordStore, C: Clock>(
    run: &mut Run<'_, O, S, C>,
    facts: &Facts,
    owned: Option<&str>,
) -> Exit {
    let Some(record) = facts.record.clone() else {
        return Exit::Nothing;
    };
    let mut reboot = false;
    if let Some(instance) = owned {
        if let Err(stop) = run.check("R2c") {
            return stopped(run, stop);
        }
        match run.os.uninstall_device(instance) {
            Ok(needs) => {
                // The device is gone, so the user's choice stands whatever happens to the rest:
                // a revert would let the next upgrade install the driver again.
                run.declined_before = None;
                reboot |= needs;
                let _ = run.os.wait_pnp_idle(PNP_IDLE);
                run.say(format!("R2c: device {instance} removed"));
            }
            Err(error) => {
                run.say(format!(
                    "R2c: device {instance} could not be removed: {error}"
                ));
                return Exit::Failed;
            }
        }
    } else {
        run.say("R2a: the record names no device CrossFX owns; no device is removed");
    }
    if let Err(stop) = run.check("R3") {
        return stopped(run, stop);
    }
    for entry in record.packages.iter().filter(|p| p.added) {
        let _ = run.remove_package(entry);
    }
    if !run.drop_record("R4") {
        return Exit::Failed;
    }
    if reboot {
        Exit::RestartNeeded
    } else {
        Exit::Changed
    }
}

const fn plan_exit(shared: bool) -> Exit {
    if shared {
        Exit::SharedDevice
    } else {
        Exit::Changed
    }
}

/// `forget` (the uninstall's "No", or a silent uninstall after exit 4): the record deleted and
/// pid 10 written on the tag; nothing else changes. An interrupted run the record describes is
/// finished or undone first (row 3), and an install that waited for a restart is committed, so
/// that no devnode is left that only the deleted record could have identified.
pub fn forget(
    os: &mut impl Os,
    store: &mut impl RecordStore,
    deadline: &Deadline<impl Clock>,
    options: &Options,
) -> Report {
    let mut run = Run::new(os, store, deadline, options);
    let exit = forget_run(&mut run);
    run.report(exit)
}

fn forget_run<O: Os, S: RecordStore, C: Clock>(run: &mut Run<'_, O, S, C>) -> Exit {
    let mut recovered = false;
    for _ in 0..6 {
        let facts = match read_facts(run) {
            Ok(facts) => facts,
            Err(exit) => return exit,
        };
        match facts.fxsound.for_remove() {
            RemoveFxsound::Installed => {
                let drop = facts
                    .record
                    .as_ref()
                    .is_some_and(|r| !decide::record_kept_at_r1(r));
                if drop && !run.begun() {
                    if run.begin().is_ok() {
                        continue;
                    }
                    run.say("R1: the original FxSound is installed; nothing is changed");
                    return Exit::FxsoundInstalled;
                }
                run.say("R1: the original FxSound is installed; nothing is changed on the system");
                if drop {
                    run.drop_record("R1");
                } else if facts.record.is_some() {
                    run.say(
                        "R1: the record stays: it describes an install that was interrupted or \
                         waits for a restart, and is the only evidence of that device",
                    );
                }
                return Exit::FxsoundInstalled;
            }
            RemoveFxsound::ProcessOnly => {
                run.say(
                    "a program named FxSound.exe is running: close it and retry; nothing changed",
                );
                return Exit::FxsoundRunning;
            }
            RemoveFxsound::Absent => {}
        }
        if facts.native.key() != HELPER_ARCH {
            return Exit::WrongArch;
        }
        let owned = facts.owned().map(|d| d.instance_id.clone());
        if facts.record.is_none() && owned.is_none() {
            if recovered {
                return Exit::Changed;
            }
            run.say("nothing of CrossFX's is recorded");
            return Exit::Nothing;
        }
        if !run.begun() {
            if let Err(exit) = run.begin() {
                return exit;
            }
            continue;
        }
        if facts.record.as_ref().is_some_and(decide::in_flight) {
            if let Err(stop) = run.check("row 3") {
                return stopped(run, stop);
            }
            if !recover(run, &facts) {
                return Exit::Failed;
            }
            recovered = true;
            continue;
        }
        if decide::restart_commit_target(&facts).is_some() {
            if !commit_restart(run, &facts) {
                return Exit::Failed;
            }
            continue;
        }
        if let Some(instance) = &owned {
            let now = run.os.now();
            let properties = [(
                tag_pid::KEPT_AT_UNINSTALL,
                TagValue::Text(kept_at_uninstall(now)),
            )];
            match run.os.write_tag(instance, &properties) {
                Ok(()) => run.say(format!("{instance}: kept at uninstall")),
                Err(error) => run.say(format!("{instance}: the tag could not be updated: {error}")),
            }
        }
        if facts.record.is_some() && !run.drop_record("forget") {
            return Exit::Failed;
        }
        return Exit::Changed;
    }
    run.say("forget did not settle");
    Exit::Failed
}

// ---- rollback --------------------------------------------------------------------------------------

/// `rollback --record-id <id>` (the `.msi`'s rollback action, rev 3 §3.2 item 2): the row-11 undo of
/// the run with that `RecordId` only; with another id, or none recorded, nothing changes (exit 2).
pub fn rollback(
    os: &mut impl Os,
    store: &mut impl RecordStore,
    deadline: &Deadline<impl Clock>,
    options: &Options,
) -> Report {
    let mut run = Run::new(os, store, deadline, options);
    let exit = rollback_run(&mut run);
    run.report(exit)
}

fn rollback_run<O: Os, S: RecordStore, C: Clock>(run: &mut Run<'_, O, S, C>) -> Exit {
    let Some(id) = run.options.record_id.clone().filter(|id| is_guid(id)) else {
        run.say("rollback needs --record-id <GUID>; nothing changed");
        return Exit::Nothing;
    };
    for _ in 0..2 {
        let facts = match read_facts(run) {
            Ok(facts) => facts,
            Err(exit) => return exit,
        };
        // Never remove the driver while FxSound is installed; that run created nothing then (row 1).
        match facts.fxsound.for_remove() {
            RemoveFxsound::Installed => return Exit::FxsoundInstalled,
            RemoveFxsound::ProcessOnly => return Exit::FxsoundRunning,
            RemoveFxsound::Absent => {}
        }
        if facts.native.key() != HELPER_ARCH {
            return Exit::WrongArch;
        }
        let Some(record) = facts.record.clone() else {
            run.say("no record: nothing of that run to undo");
            return Exit::Nothing;
        };
        if !same_guid(&record.record_id, &id) {
            run.say(format!(
                "the record is of another run ({}); nothing changed",
                record.record_id
            ));
            return Exit::Nothing;
        }
        // The undo acts on the record as read under the lock.
        if !run.begun() {
            if let Err(exit) = run.begin() {
                return exit;
            }
            continue;
        }
        run.say(format!("rollback of the run {id}"));
        return if run.undo_install(&record, false, true) {
            Exit::Changed
        } else {
            Exit::RollbackIncomplete
        };
    }
    run.say("rollback did not settle");
    Exit::Failed
}
