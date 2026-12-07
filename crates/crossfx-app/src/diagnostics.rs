//! "Save diagnostics…" in Settings ▸ Help: one text file for a bug report, made here and sent
//! nowhere.
//!
//! It holds what a report needs: the versions, how CrossFX was installed, `--status --json`,
//! `--self-test`, the audio devices with their states and roles, the last panic and the end of the
//! crash guard's log. It never holds a settings file or `browser.toml`, whose secrets are in none
//! of those either. The whole text passes [`Redaction`] before it is written: the home folder's
//! path is written as `%USERPROFILE%` or `~`, an account's SID is cut, and any long run of hex
//! digits, the form of the browser script's secrets, is hidden in case one got somewhere.

use std::fmt::Write as _;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

use crate::selftest;

/// The most of the crash guard's log that is taken, from its end.
const LOG_END: u64 = 32 * 1024;

/// What the report is made of, gathered on the GUI thread; the rest [`Sources::report`] reads for
/// itself, on a thread of its own.
pub struct Sources {
    /// The local time, as text.
    pub time: String,
    /// `--status --json` as the running instance answers it.
    pub status: String,
    /// The devices CrossFX sees, a line each.
    pub devices: String,
    /// What `--self-test` looks at.
    pub self_test: selftest::Environment,
    /// CrossFX's local folder, with the panic files and the guard's log.
    pub local_dir: Option<PathBuf>,
    /// Ask the system for its version and Windows for its endpoints; not in a test.
    pub probe: bool,
    pub redaction: Redaction,
}

impl Sources {
    /// The file's text.
    #[must_use]
    pub fn report(&self) -> String {
        let mut report = Report::default();
        report.section(
            "CrossFX",
            &format!(
                "version {}\n{}\nprogram {}\nsaved {}",
                crate::crash_test::CLI_VERSION,
                install(&self.self_test.layout, self.probe),
                self.self_test.exe.display(),
                self.time
            ),
        );
        if self.probe {
            report.section("System", &system());
        }
        report.section("crossfx --status --json", &self.status);
        report.section(
            "crossfx --self-test",
            &selftest::run(&self.self_test).to_text(),
        );
        report.section("Devices CrossFX sees", &self.devices);
        #[cfg(windows)]
        if self.probe {
            let list = crossfx_audio::endpoint_list()
                .unwrap_or_else(|err| format!("could not be listed: {err}"));
            report.section("Audio endpoints of Windows", &list);
        }
        if let Some(dir) = &self.local_dir {
            for name in [
                crate::panic_file::FILE_NAME,
                crate::panic_file::GUARD_FILE_NAME,
                crate::guard::GUARD_LOG,
            ] {
                report.section(name, &end_of(&dir.join(name)));
            }
        }
        let text = self.redaction.apply(&report.0);
        if cfg!(windows) {
            // The byte order mark and the line ends every Notepad reads.
            format!(
                "\u{feff}{}",
                text.replace("\r\n", "\n").replace('\n', "\r\n")
            )
        } else {
            text
        }
    }

    /// Write the report to `path`, whole or not at all.
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crossfx_core::atomic::write(path, self.report().as_bytes())
    }
}

#[derive(Default)]
struct Report(String);

impl Report {
    fn section(&mut self, title: &str, body: &str) {
        let _ = write!(self.0, "==== {title}\n{}\n\n", body.trim_end());
    }
}

/// How this copy was installed.
fn install(layout: &selftest::Layout, probe: bool) -> String {
    let place = match layout {
        selftest::Layout::SourceTree { root } => {
            return format!("a build in the source tree {}", root.display());
        }
        selftest::Layout::Installed { prefix } => prefix.display(),
    };
    #[cfg(windows)]
    if probe && let Ok(mode) = crossfx_audio::ModeProbe::read() {
        use crossfx_core::audio_mode::Edition;
        let kind = match mode.facts.crossfx_driver.edition {
            Edition::Setup => "installed by setup.exe",
            Edition::Msi => "installed by the .msi",
            Edition::Zip => "the .zip, or a copy no installer made",
        };
        return format!("{kind}, in {place}");
    }
    let _ = probe;
    format!("installed in {place}")
}

/// The system's name and version.
fn system() -> String {
    #[cfg(windows)]
    {
        crate::win::system::describe()
    }
    #[cfg(target_os = "linux")]
    {
        let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
        let release = read("/etc/os-release");
        let name = release
            .lines()
            .find_map(|line| line.strip_prefix("PRETTY_NAME="))
            .map_or("unknown", |name| name.trim_matches('"'));
        let variable = |name: &str| std::env::var(name).unwrap_or_else(|_| "unset".to_owned());
        format!(
            "{name}\nkernel {}\nprocessor {}\ndesktop {}\nsession {}",
            read("/proc/sys/kernel/osrelease").trim(),
            std::env::consts::ARCH,
            variable("XDG_CURRENT_DESKTOP"),
            variable("XDG_SESSION_TYPE"),
        )
    }
}

/// The end of the file at `path`, at most [`LOG_END`] of it and from the start of a line where it
/// is cut; a word where there is none.
fn end_of(path: &Path) -> String {
    let read = || -> std::io::Result<String> {
        let mut file = std::fs::File::open(path)?;
        let skipped = file.metadata()?.len().saturating_sub(LOG_END);
        file.seek(SeekFrom::Start(skipped))?;
        let mut bytes = Vec::new();
        file.take(LOG_END).read_to_end(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes);
        Ok(match text.split_once('\n') {
            Some((_, whole)) if skipped > 0 => format!("(its end)\n{whole}"),
            _ => text.into_owned(),
        })
    };
    match read() {
        Ok(text) if text.trim().is_empty() => "(empty)".to_owned(),
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => "(none)".to_owned(),
        Err(err) => format!("(could not be read: {err})"),
    }
}

// ---------------------------------------------------------------------------------------------
// What is taken out
// ---------------------------------------------------------------------------------------------

/// The spellings of the home folder's path, and what is written in their place.
#[derive(Debug, Clone, Default)]
pub struct Redaction {
    homes: Vec<String>,
    word: &'static str,
    /// Paths are the same whatever their case: Windows.
    any_case: bool,
}

impl Redaction {
    /// For this user on this system.
    #[must_use]
    pub fn of_user() -> Self {
        let home = dirs::home_dir();
        #[cfg(windows)]
        {
            let short = home.as_deref().and_then(crate::win::system::short_path);
            Self::windows(
                home.iter()
                    .map(|home| home.display().to_string())
                    .chain(short),
            )
        }
        #[cfg(not(windows))]
        {
            // A home that is a link: programs say either path.
            let real = home.as_deref().and_then(|home| home.canonicalize().ok());
            Self::linux(
                home.iter()
                    .chain(&real)
                    .map(|home| home.display().to_string()),
            )
        }
    }

    /// `homes` as Windows paths: also as JSON writes them, and with slashes.
    #[cfg(any(windows, test))]
    fn windows(homes: impl IntoIterator<Item = String>) -> Self {
        let homes = homes
            .into_iter()
            .flat_map(|home| [home.replace('\\', r"\\"), home.replace('\\', "/"), home]);
        Self::new(homes, "%USERPROFILE%", true)
    }

    #[cfg(any(not(windows), test))]
    fn linux(homes: impl IntoIterator<Item = String>) -> Self {
        Self::new(homes, "~", false)
    }

    fn new(homes: impl IntoIterator<Item = String>, word: &'static str, any_case: bool) -> Self {
        let mut homes: Vec<String> = homes
            .into_iter()
            .map(|home| home.trim_end_matches(['/', '\\']).to_owned())
            // `/` and `C:` are no home's path.
            .filter(|home| home.len() > 3)
            .collect();
        homes.sort();
        homes.dedup();
        Self {
            homes,
            word,
            any_case,
        }
    }

    /// `text` with the home folder, SIDs and long runs of hex digits taken out.
    #[must_use]
    pub fn apply(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        let mut before = None;
        while let Some(c) = rest.chars().next() {
            // Inside a word nothing begins.
            let found = if before.is_some_and(char::is_alphanumeric) {
                None
            } else {
                self.home_at(rest)
                    .map(|length| (length, self.word))
                    .or_else(|| sid_at(rest).map(|length| (length, "S-1-(hidden)")))
                    .or_else(|| hex_at(rest).map(|length| (length, "(hidden)")))
            };
            let (length, word) = found.unwrap_or((c.len_utf8(), &rest[..c.len_utf8()]));
            out.push_str(word);
            before = rest[..length].chars().next_back();
            rest = &rest[length..];
        }
        out
    }

    /// The length of the home folder's path at the start of `text`: the whole name, not the
    /// beginning of a longer one (`/home/ann` in `/home/anna`).
    fn home_at(&self, text: &str) -> Option<usize> {
        self.homes.iter().find_map(|home| {
            let mut rest = text.chars();
            let same = home.chars().all(|wanted| {
                rest.next().is_some_and(|c| {
                    c == wanted || (self.any_case && c.to_lowercase().eq(wanted.to_lowercase()))
                })
            });
            let rest = rest.as_str();
            let whole = rest
                .chars()
                .next()
                .is_none_or(|c| !(c.is_alphanumeric() || "_-".contains(c)));
            (same && whole).then(|| text.len() - rest.len())
        })
    }
}

/// The length of an account's SID at the start of `text`: longer than a well-known one's, such as
/// `S-1-5-18`.
fn sid_at(text: &str) -> Option<usize> {
    let rest = text.strip_prefix("S-1-")?;
    let length = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '-'))
        .unwrap_or(rest.len());
    (length > 16).then_some(4 + length)
}

/// The length of a word of 16 hex digits or more, letters and digits both, at the start of `text`.
fn hex_at(text: &str) -> Option<usize> {
    let length = text
        .find(|c: char| !c.is_ascii_hexdigit())
        .unwrap_or(text.len());
    let word = &text[..length];
    let whole = !text[length..].starts_with(char::is_alphanumeric);
    (length >= 16
        && whole
        && word.contains(|c: char| c.is_ascii_digit())
        && word.contains(|c: char| c.is_ascii_alphabetic()))
    .then_some(length)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "0123456789abcdef0123456789abcdef";

    fn sources(dir: &Path) -> Sources {
        let local = dir.join("local");
        std::fs::create_dir_all(&local).unwrap();
        std::fs::write(
            local.join(crate::panic_file::FILE_NAME),
            "CrossFX 1.1.1\nmessage: deliberate\n",
        )
        .unwrap();
        std::fs::write(local.join("browser.toml"), format!("key = \"{KEY}\"\n")).unwrap();
        std::fs::write(local.join("settings.toml"), "never-in-the-report = 1\n").unwrap();
        let mut log = String::new();
        for line in 0..5000 {
            let _ = writeln!(log, "guard line {line}");
        }
        std::fs::write(local.join(crate::guard::GUARD_LOG), log).unwrap();
        Sources {
            time: "2026-12-07 12:00".to_owned(),
            status: format!("{{\"device\": \"Speakers\", \"oops\": \"{KEY}\"}}"),
            devices: "output: Speakers".to_owned(),
            self_test: selftest::Environment::for_prefix(&dir.join("prefix")),
            local_dir: Some(local),
            probe: false,
            redaction: Redaction::new([dir.display().to_string()], "~", cfg!(windows)),
        }
    }

    #[test]
    fn the_report_holds_its_sections_and_neither_secrets_nor_the_home_folder() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("report.txt");
        sources(dir.path()).save(&path).expect("saved");
        let text = std::fs::read_to_string(&path).expect("UTF-8");
        for wanted in [
            "==== CrossFX",
            concat!("version ", env!("CARGO_PKG_VERSION")),
            "installed in ~",
            "saved 2026-12-07 12:00",
            "==== crossfx --status --json",
            "\"device\": \"Speakers\"",
            "==== crossfx --self-test",
            "version: ok",
            "==== Devices CrossFX sees",
            "output: Speakers",
            "==== last-panic.txt",
            "message: deliberate",
            "==== last-panic-guard.txt",
            "(none)",
            "==== guard.log",
            "(its end)",
            "guard line 4999",
        ] {
            assert!(text.contains(wanted), "{wanted:?} is missing:\n{text}");
        }
        for unwanted in [
            KEY,
            "never-in-the-report",
            "guard line 0\n",
            &dir.path().display().to_string(),
        ] {
            assert!(!text.contains(unwanted), "{unwanted:?} is there");
        }
        if cfg!(windows) {
            assert!(text.starts_with('\u{feff}'));
            assert_eq!(text.matches('\n').count(), text.matches("\r\n").count());
        }
    }

    #[test]
    fn a_report_that_cannot_be_written_is_an_error_and_leaves_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sources = sources(dir.path());
        // A file where a folder should be.
        std::fs::write(dir.path().join("taken"), "kept").unwrap();
        assert!(sources.save(&dir.path().join("taken/report.txt")).is_err());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("taken")).unwrap(),
            "kept"
        );
    }

    #[test]
    fn the_home_folder_goes_in_every_spelling_and_a_longer_name_stays() {
        let windows = Redaction::windows([
            r"C:\Users\Анна".to_owned(),
            r"C:\Users\836D~1".to_owned(),
            r"C:\".to_owned(),
        ]);
        for (text, wanted) in [
            (r"at C:\Users\Анна\x", r"at %USERPROFILE%\x"),
            (r"at c:\users\анна", "at %USERPROFILE%"),
            (r#""C:\\Users\\Анна\\x""#, r#""%USERPROFILE%\\x""#),
            ("C:/Users/Анна/x", "%USERPROFILE%/x"),
            (r"\\?\C:\Users\Анна\x", r"\\?\%USERPROFILE%\x"),
            (r"C:\Users\836D~1\Temp", r"%USERPROFILE%\Temp"),
            (r"C:\Users\Аннабель\x", r"C:\Users\Аннабель\x"),
            (r"C:\Windows", r"C:\Windows"),
        ] {
            assert_eq!(windows.apply(text), wanted);
        }
        let linux = Redaction::linux(["/home/ann/".to_owned(), "/".to_owned()]);
        for (text, wanted) in [
            ("/home/ann/.config and /home/ann", "~/.config and ~"),
            ("/home/anna/x /home/ann-b", "/home/anna/x /home/ann-b"),
            ("/Home/ann", "/Home/ann"),
        ] {
            assert_eq!(linux.apply(text), wanted);
        }
    }

    #[test]
    fn an_accounts_sid_and_a_secrets_digits_go_and_device_ids_stay() {
        let none = Redaction::default();
        assert_eq!(
            none.apply(r"\\.\pipe\crossfx-S-1-5-21-1111111111-222222222-333333333-500 is in use"),
            r"\\.\pipe\crossfx-S-1-(hidden) is in use"
        );
        assert_eq!(none.apply(&format!("key={KEY};")), "key=(hidden);");
        for kept in [
            "S-1-5-18",
            "{0.0.0.00000000}.{9444587a-6d9a-48ab-8b9a-7fe4c67d0647}",
            "alsa_output.pci-0000_00_1f.3.analog-stereo",
            "1234567890123456789",
            "",
        ] {
            assert_eq!(none.apply(kept), kept);
        }
    }
}
