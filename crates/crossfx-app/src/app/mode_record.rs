//! The app's paper record `HKCU\Software\CrossFX\Mode` (rev 4 R4-D42 / TECH-7; rev 3 §4.3): the
//! saved choice mirrored on settings saves, the effective entry and when it last changed, written
//! on every change and once at clean exit. It is Windows-only, best-effort, and a test's writer
//! has no registry at all: it keeps the last record it would have written in memory.

use crossfx_core::audio_mode::Entry;

/// The three values of the record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModeRecordSnapshot {
    /// `audio_mode` (REG_SZ): the saved choice's key.
    pub audio_mode: String,
    /// `effective` (REG_SZ): the effective entry's key, or empty when none runs.
    pub effective: String,
    /// `effective_at` (REG_QWORD): UTC FILETIME of the last change of `effective`.
    pub effective_at: u64,
}

/// The writer of the record: the Windows registry in a real run, memory in the tests.
#[derive(Debug, Clone, Default)]
pub struct ModeRecordWriter {
    /// Whether the registry is written (`false` in tests; the last record stays in memory).
    enabled: bool,
    /// The record last written (or kept in memory by a test's writer).
    last: Option<ModeRecordSnapshot>,
}

impl ModeRecordWriter {
    /// A writer for a real Windows run (`enabled`) or a test's in-memory seam.
    #[must_use]
    pub const fn new(enabled: bool) -> Self {
        Self {
            enabled,
            last: None,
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
        }
    }

    /// A real Windows writer hydrated from the existing `HKCU\Software\CrossFX\Mode` record;
    /// without an existing record the first write waits for the first resolution (no
    /// `effective=""` is written before it).
    #[must_use]
    pub fn new_loaded(enabled: bool) -> Self {
        let initial = if enabled { stored_record() } else { None };
        Self::hydrated(enabled, initial)
    }

    /// The last record written or kept, for tests.
    #[cfg(test)]
    #[must_use]
    pub const fn last(&self) -> Option<&ModeRecordSnapshot> {
        self.last.as_ref()
    }

    /// Mirror a saved choice before the engine has resolved an effective entry: an existing
    /// record keeps its `effective`/`effective_at` and only updates `audio_mode`; without one
    /// nothing is written yet (never `effective=""` before the first resolution).
    pub fn mirror_choice(&mut self, audio_mode: &str) {
        let Some(last) = self.last.as_mut() else {
            return;
        };
        if last.audio_mode == audio_mode {
            return;
        }
        last.audio_mode = audio_mode.to_owned();
        let snapshot = last.clone();
        if self.enabled
            && let Err(code) = write(&snapshot)
        {
            log::warn!(
                "could not write HKCU\\Software\\CrossFX\\Mode (Win32 error {code}): the paper \
                 record is stale"
            );
        }
    }

    /// Update the record to `audio_mode`, the effective `entry` and the clock `now_filetime`: a
    /// change of `effective` gets the new time; a mirrored `audio_mode` keeps the old time. Writes
    /// only when something changed; a registry failure is logged and never fails the app.
    pub fn update(&mut self, audio_mode: &str, entry: Option<Entry>, now_filetime: u64) {
        let effective = entry.map_or("", Entry::key);
        let effective_at = match &self.last {
            Some(last) if last.effective == effective => last.effective_at,
            _ => now_filetime,
        };
        let snapshot = ModeRecordSnapshot {
            audio_mode: audio_mode.to_owned(),
            effective: effective.to_owned(),
            effective_at,
        };
        if self.last.as_ref() == Some(&snapshot) {
            return;
        }
        if self.enabled
            && let Err(code) = write(&snapshot)
        {
            log::warn!(
                "could not write HKCU\\Software\\CrossFX\\Mode (Win32 error {code}): the paper \
                 record is stale"
            );
        }
        self.last = Some(snapshot);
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
        writer.update("auto", Some(Entry::Cable), 100);
        assert_eq!(
            writer.last(),
            Some(&ModeRecordSnapshot {
                audio_mode: "auto".to_owned(),
                effective: "cable".to_owned(),
                effective_at: 100,
            })
        );
        // The same effective entry keeps its time when only the choice changes.
        writer.update("cable", Some(Entry::Cable), 200);
        assert_eq!(writer.last().map(|record| record.effective_at), Some(100));
        assert_eq!(
            writer.last().map(|record| record.audio_mode.as_str()),
            Some("cable")
        );
        // Another effective entry takes the new time.
        writer.update("cable", None, 300);
        assert_eq!(
            writer.last(),
            Some(&ModeRecordSnapshot {
                audio_mode: "cable".to_owned(),
                effective: String::new(),
                effective_at: 300,
            })
        );
        // No effective entry again at another time: still the same record, no new time.
        writer.update("cable", None, 400);
        assert_eq!(writer.last().map(|record| record.effective_at), Some(300));
    }

    #[test]
    fn a_hydrated_record_keeps_effective_at_across_a_restart_and_mirrors_before_resolution() {
        let stored = ModeRecordSnapshot {
            audio_mode: "auto".to_owned(),
            effective: "cable".to_owned(),
            effective_at: 100,
        };
        let mut writer = ModeRecordWriter::hydrated(false, Some(stored));
        // A settings save before the first resolution mirrors only the choice.
        writer.mirror_choice("cable");
        assert_eq!(
            writer.last(),
            Some(&ModeRecordSnapshot {
                audio_mode: "cable".to_owned(),
                effective: "cable".to_owned(),
                effective_at: 100,
            })
        );
        // The first resolution with the same effective entry keeps effective_at.
        writer.update("cable", Some(Entry::Cable), 500);
        assert_eq!(writer.last().map(|record| record.effective_at), Some(100));
        // A different effective entry takes the new time.
        writer.update("auto", Some(Entry::Apo), 600);
        assert_eq!(writer.last().map(|record| record.effective_at), Some(600));
        // Without a stored record nothing is written before the first resolution.
        let mut fresh = ModeRecordWriter::new(false);
        fresh.mirror_choice("apo");
        assert_eq!(fresh.last(), None);
        fresh.update("apo", Some(Entry::Apo), 700);
        assert_eq!(
            fresh.last(),
            Some(&ModeRecordSnapshot {
                audio_mode: "apo".to_owned(),
                effective: "apo".to_owned(),
                effective_at: 700,
            })
        );
    }
}
