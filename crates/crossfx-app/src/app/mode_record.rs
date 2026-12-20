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

    /// The last record written or kept, for tests.
    #[cfg(test)]
    #[must_use]
    pub const fn last(&self) -> Option<&ModeRecordSnapshot> {
        self.last.as_ref()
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
}
