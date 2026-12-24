//! The app's paper record `HKCU\Software\CrossFX\Mode` (rev 4 R4-D42 / TECH-7; rev 3 §4.3): the
//! saved choice mirrored on settings saves, the effective entry and when it last changed, written
//! on every change and once at clean exit. It is Windows-only, best-effort, and a test's writer
//! has no registry at all: it keeps the last record it would have written in memory.

use crossfx_core::audio_mode::Entry;

/// The four values of the record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModeRecordSnapshot {
    /// `audio_mode` (REG_SZ): the saved choice's key.
    pub audio_mode: String,
    /// `effective` (REG_SZ): the effective entry's key, or empty when none runs.
    pub effective: String,
    /// `effective_at` (REG_QWORD): UTC FILETIME of the last change of `effective`.
    pub effective_at: u64,
    /// `mic_apo_due` (REG_SZ): the selected microphone the capture APO is due on, or the empty
    /// string when it is not due (written even when empty, never deleted; plan 2.2).
    pub mic_apo_due: String,
}

/// The writer of the record: the Windows registry in a real run, memory in the tests.
#[derive(Debug, Clone, Default)]
pub struct ModeRecordWriter {
    /// Whether the registry is written (`false` in tests; the last record stays in memory).
    enabled: bool,
    /// The record last written (or kept in memory by a test's writer).
    last: Option<ModeRecordSnapshot>,
    /// `mic_apo_keep`: the microphones the capture APO stays on although another one is due, as
    /// bare endpoint GUIDs. Beside the record and not in it: it is written by itself, and always
    /// before the `mic_apo_due` it goes with, since the removal task may run between the two.
    keep: Vec<String>,
    /// The last write of the record failed: what the helper reads is an older one.
    failed: bool,
    /// The same of `keep`.
    keep_failed: bool,
}

impl ModeRecordWriter {
    /// A writer for a real Windows run (`enabled`) or a test's in-memory seam.
    #[must_use]
    pub const fn new(enabled: bool) -> Self {
        Self {
            enabled,
            last: None,
            keep: Vec::new(),
            failed: false,
            keep_failed: false,
        }
    }

    /// A writer starting from `initial` (a test's seam for a record already in HKCU, or a
    /// restart): keeping the existing `effective`/`effective_at` lets a restart with the same
    /// effective entry preserve when it last changed.
    #[must_use]
    pub fn hydrated(enabled: bool, initial: Option<ModeRecordSnapshot>) -> Self {
        Self {
            enabled,
            last: initial,
            keep: Vec::new(),
            failed: false,
            keep_failed: false,
        }
    }

    /// A real Windows writer hydrated from the existing `HKCU\Software\CrossFX\Mode` record;
    /// without an existing record the first write waits for the first resolution (no
    /// `effective=""` is written before it).
    #[must_use]
    pub fn new_loaded(enabled: bool) -> Self {
        let initial = if enabled { stored_record() } else { None };
        Self {
            keep: if enabled { stored_keep() } else { Vec::new() },
            ..Self::hydrated(enabled, initial)
        }
    }

    /// The last record written or kept, for tests.
    #[cfg(test)]
    #[must_use]
    pub const fn last(&self) -> Option<&ModeRecordSnapshot> {
        self.last.as_ref()
    }

    /// The `mic_apo_due` last written or read; empty when nothing is due, or nothing was written.
    #[must_use]
    pub fn mic_apo_due(&self) -> &str {
        self.last
            .as_ref()
            .map_or("", |last| last.mic_apo_due.as_str())
    }

    /// The microphones that stay set up although another one is due.
    #[must_use]
    pub fn mic_apo_keep(&self) -> &[String] {
        &self.keep
    }

    /// Whether what the helper reads is the last record: no write of it failed.
    #[must_use]
    pub const fn written(&self) -> bool {
        !self.failed && !self.keep_failed
    }

    /// The registry refuses every write from now on, as far as [`Self::written`] says.
    #[cfg(all(test, windows))]
    pub fn fail(&mut self) {
        self.failed = true;
    }

    /// Write `mic_apo_keep`, before the `mic_apo_due` it goes with. Returns whether it changed.
    pub fn set_mic_apo_keep(&mut self, keep: Vec<String>) -> bool {
        let changed = self.keep != keep;
        if self.enabled && (changed || self.keep_failed) {
            let result = write_keep(&crossfx_core::apo_vendor::keep_text(&keep));
            self.keep_failed = result.is_err();
            if let Err(code) = result {
                log::warn!("could not write mic_apo_keep (Win32 error {code})");
            }
        }
        self.keep = keep;
        changed
    }

    /// Put `mic_apo_due` back to what it was before a run that changed nothing.
    pub fn restore_mic_apo_due(&mut self, due: &str) {
        if let Some(last) = self.last.as_mut()
            && last.mic_apo_due != due
        {
            due.clone_into(&mut last.mic_apo_due);
            self.store();
        }
    }

    /// Write the last record, and remember whether that worked.
    fn store(&mut self) {
        let Some(snapshot) = self.last.as_ref().filter(|_| self.enabled) else {
            return;
        };
        let result = write(snapshot);
        self.failed = result.is_err();
        if let Err(code) = result {
            log::warn!(
                "could not write HKCU\\Software\\CrossFX\\Mode (Win32 error {code}): the paper \
                 record is stale"
            );
        }
    }

    /// Mirror a saved choice before the engine has resolved an effective entry: an existing
    /// record keeps its `effective`/`effective_at` and only updates `audio_mode` and
    /// `mic_apo_due`; without one nothing is written yet (never `effective=""` before the first
    /// resolution). Returns whether `mic_apo_due` changed.
    pub fn mirror_choice(&mut self, audio_mode: &str, mic_apo_due: Option<&str>) -> bool {
        let Some(last) = self.last.as_mut() else {
            return false;
        };
        let current = last.mic_apo_due.clone();
        let target = mic_apo_due.unwrap_or(&current);
        let due_changed = mic_apo_due.is_some() && target != current;
        if last.audio_mode == audio_mode && !due_changed {
            return false;
        }
        last.audio_mode = audio_mode.to_owned();
        last.mic_apo_due = target.to_owned();
        self.store();
        due_changed
    }

    /// Update the record to `audio_mode`, the effective `entry`, the clock `now_filetime` and the
    /// due capture microphone `mic_apo_due`: a change of `effective` gets the new time; a
    /// mirrored `audio_mode` keeps the old time. Writes only when something changed; a registry
    /// failure is logged and never fails the app. Returns whether `mic_apo_due` changed (the
    /// caller wakes the capture-removal task on it).
    pub fn update(
        &mut self,
        audio_mode: &str,
        entry: Option<Entry>,
        now_filetime: u64,
        mic_apo_due: Option<&str>,
    ) -> bool {
        let effective = entry.map_or("", Entry::key);
        let effective_at = match &self.last {
            Some(last) if last.effective == effective => last.effective_at,
            _ => now_filetime,
        };
        let previous_due = self
            .last
            .as_ref()
            .map_or("", |last| last.mic_apo_due.as_str());
        let due_changed = match mic_apo_due {
            Some(due) => self
                .last
                .as_ref()
                .map_or(!due.is_empty(), |last| last.mic_apo_due != due),
            None => false,
        };
        let snapshot = ModeRecordSnapshot {
            audio_mode: audio_mode.to_owned(),
            effective: effective.to_owned(),
            effective_at,
            mic_apo_due: mic_apo_due.unwrap_or(previous_due).to_owned(),
        };
        if self.last.as_ref() == Some(&snapshot) {
            if self.failed {
                self.store();
            }
            return false;
        }
        self.last = Some(snapshot);
        self.store();
        due_changed
    }

    /// Write the last record once more if there is one (the clean exit), best-effort.
    pub fn flush(&self) {
        if !self.enabled {
            return;
        }
        if let Some(snapshot) = &self.last
            && let Err(code) = write(snapshot)
        {
            log::warn!(
                "could not write HKCU\\Software\\CrossFX\\Mode on exit (Win32 error {code})"
            );
        }
    }
}

#[cfg(windows)]
fn write(record: &ModeRecordSnapshot) -> Result<(), u32> {
    crate::win::apo_state::write_mode_record(record)
}

#[cfg(not(windows))]
fn write(_record: &ModeRecordSnapshot) -> Result<(), u32> {
    Ok(())
}

#[cfg(windows)]
fn write_keep(text: &str) -> Result<(), u32> {
    crate::win::apo_state::write_mic_apo_keep(text)
}

#[cfg(not(windows))]
fn write_keep(_text: &str) -> Result<(), u32> {
    Ok(())
}

#[cfg(windows)]
fn stored_keep() -> Vec<String> {
    crate::win::apo_state::read_mic_apo_keep()
}

#[cfg(not(windows))]
fn stored_keep() -> Vec<String> {
    Vec::new()
}

#[cfg(windows)]
fn stored_record() -> Option<ModeRecordSnapshot> {
    crate::win::apo_state::read_mode_record()
}

#[cfg(not(windows))]
fn stored_record() -> Option<ModeRecordSnapshot> {
    None
}

/// The current time as a UTC FILETIME (100 ns ticks since 1601-01-01), saturating at the epoch.
#[must_use]
pub fn now_filetime() -> u64 {
    const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let ticks = since
        .as_secs()
        .saturating_mul(10_000_000)
        .saturating_add(u64::from(since.subsec_nanos() / 100));
    UNIX_EPOCH_TICKS.saturating_add(ticks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_keeps_the_time_of_the_effective_change_and_mirrors_the_choice() {
        let mut writer = ModeRecordWriter::new(false);
        assert!(!writer.update("auto", Some(Entry::Cable), 100, Some("")));
        assert_eq!(
            writer.last(),
            Some(&ModeRecordSnapshot {
                audio_mode: "auto".to_owned(),
                effective: "cable".to_owned(),
                effective_at: 100,
                mic_apo_due: String::new(),
            })
        );
        // The same effective entry keeps its time when only the choice changes.
        assert!(!writer.update("cable", Some(Entry::Cable), 200, Some("")));
        assert_eq!(writer.last().map(|record| record.effective_at), Some(100));
        assert_eq!(
            writer.last().map(|record| record.audio_mode.as_str()),
            Some("cable")
        );
        // Another effective entry takes the new time.
        writer.update("cable", None, 300, Some(""));
        assert_eq!(
            writer.last(),
            Some(&ModeRecordSnapshot {
                audio_mode: "cable".to_owned(),
                effective: String::new(),
                effective_at: 300,
                mic_apo_due: String::new(),
            })
        );
        // No effective entry again at another time: still the same record, no new time.
        writer.update("cable", None, 400, Some(""));
        assert_eq!(writer.last().map(|record| record.effective_at), Some(300));
        // A due microphone is written and reported; a non-empty due from no prior record wakes.
        assert!(writer.update("auto", Some(Entry::Apo), 500, Some("{0.0.1.0}.{mic}")));
        assert_eq!(
            writer.last().map(|record| record.mic_apo_due.as_str()),
            Some("{0.0.1.0}.{mic}")
        );
        assert!(!writer.update("auto", Some(Entry::Apo), 600, Some("{0.0.1.0}.{mic}")));
        // Unknown due (`None`) preserves the recorded due and never reports a change.
        assert!(!writer.update("auto", Some(Entry::Apo), 650, None));
        assert_eq!(
            writer.last().map(|record| record.mic_apo_due.as_str()),
            Some("{0.0.1.0}.{mic}")
        );
        // Emptying the due microphone reports the change, even with no other field moving.
        assert!(writer.update("auto", Some(Entry::Apo), 700, Some("")));
        assert_eq!(
            writer.last().map(|record| record.mic_apo_due.as_str()),
            Some("")
        );
        assert!(!writer.update("auto", Some(Entry::Apo), 800, Some("")));
    }

    #[test]
    fn a_hydrated_record_keeps_effective_at_across_a_restart_and_mirrors_before_resolution() {
        let stored = ModeRecordSnapshot {
            audio_mode: "auto".to_owned(),
            effective: "cable".to_owned(),
            effective_at: 100,
            mic_apo_due: String::new(),
        };
        let mut writer = ModeRecordWriter::hydrated(false, Some(stored));
        // A settings save before the first resolution mirrors only the choice.
        writer.mirror_choice("cable", Some(""));
        assert_eq!(
            writer.last(),
            Some(&ModeRecordSnapshot {
                audio_mode: "cable".to_owned(),
                effective: "cable".to_owned(),
                effective_at: 100,
                mic_apo_due: String::new(),
            })
        );
        assert!(writer.mirror_choice("cable", Some("{0.0.1.0}.{mic}")));
        assert_eq!(
            writer.last().map(|record| record.mic_apo_due.as_str()),
            Some("{0.0.1.0}.{mic}")
        );
        // The first resolution with the same effective entry keeps effective_at.
        writer.update("cable", Some(Entry::Cable), 500, Some("{0.0.1.0}.{mic}"));
        assert_eq!(writer.last().map(|record| record.effective_at), Some(100));
        // A different effective entry takes the new time.
        writer.update("auto", Some(Entry::Apo), 600, Some("{0.0.1.0}.{mic}"));
        assert_eq!(writer.last().map(|record| record.effective_at), Some(600));
        // Without a stored record nothing is written before the first resolution.
        let mut fresh = ModeRecordWriter::new(false);
        fresh.mirror_choice("apo", Some(""));
        assert_eq!(fresh.last(), None);
        fresh.update("apo", Some(Entry::Apo), 700, Some(""));
        assert_eq!(
            fresh.last(),
            Some(&ModeRecordSnapshot {
                audio_mode: "apo".to_owned(),
                effective: "apo".to_owned(),
                effective_at: 700,
                mic_apo_due: String::new(),
            })
        );
    }
}
