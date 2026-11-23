//! `browser.toml`: the secrets CrossFX shares with the browser script, and what it remembers of
//! the script (design §2.2 "Secrets", §7).
//!
//! ```toml
//! key = "<32 hex>"        # K: sent by the script in the X-CrossFX-Key header
//! proof = "<32 hex>"      # S: returned by the server in X-CrossFX-Proof, checked by the script
//! events = "<16 hex>"     # E: the duplicate guard's event token, random, not derived from K or S
//! last_port = 27463       # the port CrossFX last listened on for a whole run
//! script_seen = 1         # the newest script revision ever seen polling (0 = never)
//! last_seen_day = 20414   # the day (days since 1970-01-01, UTC) a script last polled
//! ```
//!
//! The file lives in [`Settings::local_dir`] (`%LOCALAPPDATA%\CrossFX`, `~/.local/share/crossfx`),
//! not in `settings.toml`: that one may be a link into a public dotfile repository, is usually
//! readable by everyone on Linux and roams on Windows. It is written with
//! [`crossfx_core::atomic::write_private`]: on Linux mode 600 from its first byte.
//!
//! # The three secrets go together
//!
//! `K`, `S` and `E` are only ever generated together ([`Secrets`] has no other constructor), and a
//! file in which any of them is missing or not what this module writes gets all three new
//! ([`Origin::Regenerated`], fix V-5). Regenerating `E` alone would break the duplicate guard:
//! copies of the script installed earlier carry the old `E` with a still valid `K`, a copy
//! installed later the new `E`, and the two would never hear each other's probe. With a new `K`,
//! every old copy gets only `404`s, never applies a rate, and the interface asks for a reinstall.
//! The other fields are kept.
//!
//! # Where the secrets never go
//!
//! Not into a URL (the install link carries a nonce, never `K`), not into the log, `--status`,
//! `--watch`, D-Bus, `--self-test` or a diagnostics file (status says only `"key": true`), and not
//! into the landing page. Only the served script carries them, in its `CONFIG_JSON` literal. Their
//! [`Debug`] output is a placeholder, so a `{:?}` of anything holding them shows none of them.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crossfx_core::Settings;
use serde::Serialize;

use super::PORT_CANDIDATES;

/// The file's name in [`Settings::local_dir`].
pub const FILE_NAME: &str = "browser.toml";

/// `K` and `S`: 128 bits each, written as 32 lower-case hex digits.
const SECRET_BYTES: usize = 16;
/// `E`: 64 bits, written as 16 lower-case hex digits.
const EVENTS_BYTES: usize = 8;

/// The newest script revision the file records; the script's own `@version` is 1–999.
const MAX_SCRIPT_REV: u32 = 999;

/// Whether this module reads `key`; every other key of the file is kept as it was read. (A
/// `match`, not a table of strings: the translation audit reads every string table of this crate
/// as interface text.)
fn is_known_key(key: &str) -> bool {
    matches!(
        key,
        "key" | "proof" | "events" | "last_port" | "script_seen" | "last_seen_day"
    )
}

/// The script's three secrets: the key `K` it sends, the proof `S` the server answers with, and
/// the event token `E` of its duplicate guard. Made only by [`Secrets::generate`] or read whole
/// from the file, so that no path can pair a new `E` with an old `K`.
#[derive(Clone, PartialEq, Eq)]
pub struct Secrets {
    key: String,
    proof: String,
    events: String,
}

/// Never the values: see the module's notes.
impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secrets { key: <hidden>, proof: <hidden>, events: <hidden> }")
    }
}

impl Secrets {
    /// Three new secrets from the system's random source, `E` sharing no run of digits with `K`
    /// or `S` (and `K` differing from `S`), so that none can be taken for a part of another.
    ///
    /// # Errors
    /// The system's random source failed.
    pub fn generate() -> std::io::Result<Self> {
        loop {
            let mut bytes = [0_u8; 2 * SECRET_BYTES + EVENTS_BYTES];
            getrandom::fill(&mut bytes).map_err(|err| {
                std::io::Error::other(format!("the system's random source failed: {err}"))
            })?;
            let (key, rest) = bytes.split_at(SECRET_BYTES);
            let (proof, events) = rest.split_at(SECRET_BYTES);
            let secrets = Self {
                key: hex(key),
                proof: hex(proof),
                events: hex(events),
            };
            if secrets.key != secrets.proof
                && !secrets.key.contains(&secrets.events)
                && !secrets.proof.contains(&secrets.events)
            {
                return Ok(secrets);
            }
        }
    }

    /// The three read from a file, or `None` unless every one is what [`Secrets::generate`]
    /// writes: lower-case hex of the right length, `K` and `S` different.
    fn from_parts(key: Option<&str>, proof: Option<&str>, events: Option<&str>) -> Option<Self> {
        let (key, proof, events) = (key?, proof?, events?);
        let valid = is_hex(key, 2 * SECRET_BYTES)
            && is_hex(proof, 2 * SECRET_BYTES)
            && is_hex(events, 2 * EVENTS_BYTES)
            && key != proof;
        valid.then(|| Self {
            key: key.to_owned(),
            proof: proof.to_owned(),
            events: events.to_owned(),
        })
    }

    /// `K`, for the served script's `CONFIG_JSON` only.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// `S`, for the `X-CrossFX-Proof` header and the served script's `CONFIG_JSON` only.
    #[must_use]
    pub fn proof(&self) -> &str {
        &self.proof
    }

    /// `E`, for the served script's `CONFIG_JSON` only.
    #[must_use]
    pub fn events(&self) -> &str {
        &self.events
    }

    /// Whether `offered` (the `X-CrossFX-Key` header) is `K`, in a time that does not depend on
    /// where the two first differ.
    #[must_use]
    pub fn key_matches(&self, offered: &str) -> bool {
        constant_time_eq(self.key.as_bytes(), offered.as_bytes())
    }
}

/// `bytes` as lower-case hex.
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(2 * bytes.len()), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

/// Whether `text` is exactly `len` lower-case hex digits.
fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Whether `a` and `b` are equal, comparing every byte whatever the first difference. A
/// difference in length is answered at once: the length of `K` is no secret.
pub(super) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0_u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Days since 1970-01-01 (UTC) at `now`, the unit of [`BrowserFile::last_seen_day`].
#[must_use]
pub fn unix_day(now: SystemTime) -> u32 {
    let secs = now
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    u32::try_from(secs / 86_400).unwrap_or(u32::MAX)
}

/// Where the file came from at a load ([`BrowserFile::load`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Read, secrets and all: installed scripts keep working.
    Read,
    /// There was no file: new secrets, and no script can have the old ones.
    Created,
    /// There was a file, but it could not be read, or its secrets were missing or invalid: all
    /// three are new, and every script installed before needs a reinstall, which the interface
    /// says.
    Regenerated,
}

/// `browser.toml`: the secrets, and what CrossFX remembers of the script.
#[derive(Debug, Clone, PartialEq)]
pub struct BrowserFile {
    secrets: Secrets,
    /// The port CrossFX last listened on for a whole run, first in the server's and new scripts'
    /// search; only one of [`PORT_CANDIDATES`].
    pub last_port: Option<u16>,
    /// The newest script revision ever seen polling, 0 for never (1–999 otherwise).
    pub script_seen: u32,
    /// The day ([`unix_day`]) a script last polled, for «Скрипт для браузера молчит, дней: %s».
    pub last_seen_day: Option<u32>,
    /// Every key of the file this version does not know, kept and written back as it was read.
    extra: toml::Table,
}

/// The file as it is written.
#[derive(Serialize)]
struct OnDisk<'a> {
    key: &'a str,
    proof: &'a str,
    events: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_port: Option<u16>,
    script_seen: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_seen_day: Option<u32>,
    #[serde(flatten)]
    extra: &'a toml::Table,
}

/// What the file starts with: it is not a file to share.
const HEADER: &str = "# CrossFX's browser script secrets. Do not share this file: anyone with it \
                      can talk to CrossFX as the script.\n";

impl BrowserFile {
    /// A new file: new secrets, nothing remembered.
    ///
    /// # Errors
    /// The system's random source failed.
    pub fn new() -> std::io::Result<Self> {
        Ok(Self {
            secrets: Secrets::generate()?,
            last_port: None,
            script_seen: 0,
            last_seen_day: None,
            extra: toml::Table::new(),
        })
    }

    /// Where the file lives: `browser.toml` in [`Settings::local_dir`].
    #[must_use]
    pub fn path() -> Option<PathBuf> {
        Settings::local_dir().map(|dir| dir.join(FILE_NAME))
    }

    /// The secrets.
    #[must_use]
    pub const fn secrets(&self) -> &Secrets {
        &self.secrets
    }

    /// Read the file at `path`, leniently, and say where its secrets came from. Writes nothing:
    /// new secrets reach the disk at the caller's [`BrowserFile::save`].
    ///
    /// - No file: new secrets ([`Origin::Created`]).
    /// - A file that cannot be read or is not TOML: new secrets, nothing kept
    ///   ([`Origin::Regenerated`]).
    /// - Any of `K`, `S` or `E` missing or invalid: all three new, the other fields kept
    ///   ([`Origin::Regenerated`]).
    /// - A field other than the secrets that is not what this module writes (a port that is not
    ///   a candidate, a revision out of range, a day that is not a number): that field's default,
    ///   the rest kept.
    ///
    /// # Errors
    /// Another program holds the file open on Windows (a scanner, a backup), even after a moment's
    /// wait ([`crossfx_core::held`]): its secrets may well be good, so nothing is decided now;
    /// try again later. Or the system's random source failed.
    pub fn load(path: &Path) -> std::io::Result<(Self, Origin)> {
        Self::load_with(path, crossfx_core::held::read_to_string)
    }

    /// [`BrowserFile::load`] with no wait for a holder: a retry on the GUI thread, which already
    /// waited once (review finding pb6).
    ///
    /// # Errors
    /// As [`BrowserFile::load`], at the first held read.
    pub fn load_now(path: &Path) -> std::io::Result<(Self, Origin)> {
        Self::load_with(path, |path| std::fs::read_to_string(path))
    }

    fn load_with(
        path: &Path,
        read: impl Fn(&Path) -> std::io::Result<String>,
    ) -> std::io::Result<(Self, Origin)> {
        let text = match read(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok((Self::new()?, Origin::Created));
            }
            Err(err) if crossfx_core::held::is_held(&err) => return Err(err),
            Err(err) => {
                log::warn!(
                    "{}: {err}; the browser script needs installing again",
                    path.display()
                );
                return Ok((Self::new()?, Origin::Regenerated));
            }
        };
        let Ok(mut table) = text.parse::<toml::Table>() else {
            log::warn!(
                "{}: not a TOML file; the browser script needs installing again",
                path.display()
            );
            return Ok((Self::new()?, Origin::Regenerated));
        };
        let string = |table: &toml::Table, key: &str| -> Option<String> {
            table
                .get(key)
                .and_then(toml::Value::as_str)
                .map(str::to_owned)
        };
        let (key, proof, events) = (
            string(&table, "key"),
            string(&table, "proof"),
            string(&table, "events"),
        );
        let integer = |key: &str| table.get(key).and_then(toml::Value::as_integer);
        let last_port = integer("last_port")
            .and_then(|port| u16::try_from(port).ok())
            .filter(|port| PORT_CANDIDATES.contains(port));
        let script_seen = integer("script_seen")
            .and_then(|rev| u32::try_from(rev).ok())
            .filter(|rev| *rev <= MAX_SCRIPT_REV)
            .unwrap_or(0);
        let last_seen_day = integer("last_seen_day").and_then(|day| u32::try_from(day).ok());
        let known: Vec<String> = table
            .keys()
            .filter(|key| is_known_key(key))
            .cloned()
            .collect();
        for key in known {
            table.remove(&key);
        }
        let (secrets, origin) =
            match Secrets::from_parts(key.as_deref(), proof.as_deref(), events.as_deref()) {
                Some(secrets) => (secrets, Origin::Read),
                None => {
                    log::warn!(
                        "{}: the browser script's secrets are missing or invalid; making all \
                         three anew, and the script needs installing again",
                        path.display()
                    );
                    (Secrets::generate()?, Origin::Regenerated)
                }
            };
        Ok((
            Self {
                secrets,
                last_port,
                script_seen,
                last_seen_day,
                extra: table,
            },
            origin,
        ))
    }

    /// The file's text, as [`BrowserFile::save`] writes it.
    ///
    /// # Panics
    /// Never: every field is a string, an integer or a table read from TOML.
    #[must_use]
    pub fn to_toml(&self) -> String {
        let on_disk = OnDisk {
            key: &self.secrets.key,
            proof: &self.secrets.proof,
            events: &self.secrets.events,
            last_port: self.last_port,
            script_seen: self.script_seen,
            last_seen_day: self.last_seen_day,
            extra: &self.extra,
        };
        let body = toml::to_string_pretty(&on_disk).expect("browser.toml serialises");
        format!("{HEADER}{body}")
    }

    /// Write the file to `path`, atomically, readable by this user only.
    ///
    /// # Errors
    /// The file could not be written; whatever was there is unchanged.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crossfx_core::atomic::write_private(path, self.to_toml().as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("crossfx-browser-secrets-")
            .tempdir()
            .expect("a scratch directory")
    }

    /// A file with the given lines, loaded.
    fn load_lines(lines: &str) -> (BrowserFile, Origin) {
        let dir = temp_dir();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, lines).expect("write");
        BrowserFile::load(&path).expect("loads")
    }

    const K: &str = "0123456789abcdef0123456789abcdef";
    const S: &str = "fedcba9876543210fedcba9876543210";
    const E: &str = "a1b2c3d4e5f60718";

    fn good(extra: &str) -> String {
        format!("key = \"{K}\"\nproof = \"{S}\"\nevents = \"{E}\"\n{extra}")
    }

    #[test]
    fn the_three_secrets_are_made_together_and_apart() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..200 {
            let secrets = Secrets::generate().expect("random");
            assert!(is_hex(secrets.key(), 32), "{}", secrets.key());
            assert!(is_hex(secrets.proof(), 32));
            assert!(is_hex(secrets.events(), 16));
            assert_ne!(secrets.key(), secrets.proof());
            assert!(!secrets.key().contains(secrets.events()));
            assert!(!secrets.proof().contains(secrets.events()));
            assert!(seen.insert(secrets.key().to_owned()), "a key came twice");
            assert!(seen.insert(secrets.proof().to_owned()));
            assert!(seen.insert(secrets.events().to_owned()));
        }
    }

    #[test]
    fn a_file_round_trips_and_keeps_what_a_later_version_wrote() {
        let dir = temp_dir();
        let path = dir.path().join("nested").join(FILE_NAME);
        let (mut file, origin) = BrowserFile::load(&path).expect("loads");
        assert_eq!(origin, Origin::Created);
        assert!(!path.exists(), "a load writes nothing");
        file.last_port = Some(21463);
        file.script_seen = 3;
        file.last_seen_day = Some(20_414);
        file.extra
            .insert("later".into(), toml::Value::String("kept".into()));
        file.save(&path).expect("save");

        let text = std::fs::read_to_string(&path).expect("read");
        assert!(
            text.starts_with("# CrossFX's browser script secrets."),
            "{text}"
        );
        for line in [
            format!("key = \"{}\"", file.secrets().key()),
            format!("proof = \"{}\"", file.secrets().proof()),
            format!("events = \"{}\"", file.secrets().events()),
            "last_port = 21463".to_owned(),
            "script_seen = 3".to_owned(),
            "last_seen_day = 20414".to_owned(),
            "later = \"kept\"".to_owned(),
        ] {
            assert!(text.lines().any(|l| l == line), "{line:?} not in:\n{text}");
        }
        let (back, origin) = BrowserFile::load(&path).expect("loads");
        assert_eq!(origin, Origin::Read);
        assert_eq!(back, file);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).expect("stat").permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{mode:o}");
        }
    }

    #[test]
    fn a_fresh_file_remembers_nothing() {
        let file = BrowserFile::new().expect("random");
        assert_eq!(file.last_port, None);
        assert_eq!(file.script_seen, 0);
        assert_eq!(file.last_seen_day, None);
        let text = file.to_toml();
        assert!(!text.contains("last_port"), "{text}");
        assert!(!text.contains("last_seen_day"), "{text}");
        assert!(text.contains("script_seen = 0"), "{text}");
    }

    #[test]
    fn a_good_file_reads_as_it_is() {
        let (file, origin) = load_lines(&good(
            "last_port = 23463\nscript_seen = 2\nlast_seen_day = 20400\n",
        ));
        assert_eq!(origin, Origin::Read);
        assert_eq!(
            (
                file.secrets().key(),
                file.secrets().proof(),
                file.secrets().events()
            ),
            (K, S, E)
        );
        assert_eq!(file.last_port, Some(23463));
        assert_eq!(file.script_seen, 2);
        assert_eq!(file.last_seen_day, Some(20_400));
    }

    #[test]
    fn any_secret_missing_or_invalid_makes_all_three_anew_and_keeps_the_rest() {
        let rest = "last_port = 25463\nscript_seen = 7\nlast_seen_day = 20000\n";
        let upper = K.to_uppercase();
        let short = &K[..31];
        let cases = [
            // E missing or invalid: the case of fix V-5.
            format!("key = \"{K}\"\nproof = \"{S}\"\n{rest}"),
            format!("key = \"{K}\"\nproof = \"{S}\"\nevents = \"xyz\"\n{rest}"),
            format!("key = \"{K}\"\nproof = \"{S}\"\nevents = \"{E}0\"\n{rest}"),
            format!("key = \"{K}\"\nproof = \"{S}\"\nevents = 12\n{rest}"),
            // K or S missing or invalid.
            format!("proof = \"{S}\"\nevents = \"{E}\"\n{rest}"),
            format!("key = \"{short}\"\nproof = \"{S}\"\nevents = \"{E}\"\n{rest}"),
            format!("key = \"{upper}\"\nproof = \"{S}\"\nevents = \"{E}\"\n{rest}"),
            format!("key = \"{K}\"\nevents = \"{E}\"\n{rest}"),
            format!("key = \"{K}\"\nproof = [1]\nevents = \"{E}\"\n{rest}"),
            format!("key = \"{K}\"\nproof = \"{K}\"\nevents = \"{E}\"\n{rest}"),
        ];
        for text in cases {
            let (file, origin) = load_lines(&text);
            assert_eq!(origin, Origin::Regenerated, "{text}");
            let secrets = file.secrets();
            // No path writes a new E beside the old K (or S): all three are new.
            assert_ne!(secrets.key(), K, "{text}");
            assert_ne!(secrets.proof(), S, "{text}");
            assert_ne!(secrets.events(), E, "{text}");
            assert!(is_hex(secrets.key(), 32) && is_hex(secrets.events(), 16));
            assert_eq!(file.last_port, Some(25463), "{text}");
            assert_eq!(file.script_seen, 7, "{text}");
            assert_eq!(file.last_seen_day, Some(20_000), "{text}");
            assert!(file.extra.is_empty(), "{text}: {:?}", file.extra);
        }
    }

    #[test]
    fn a_file_that_is_not_toml_or_cannot_be_read_starts_over() {
        let (file, origin) = load_lines("key = \"unterminated\nlast_port = 27463\n");
        assert_eq!(origin, Origin::Regenerated);
        assert_eq!(file.last_port, None);
        assert_eq!(file.script_seen, 0);

        // A directory in the file's place cannot be read: new secrets, and a save fails loudly.
        let dir = temp_dir();
        let path = dir.path().join(FILE_NAME);
        std::fs::create_dir(&path).expect("a directory");
        let (file, origin) = BrowserFile::load(&path).expect("loads");
        assert_eq!(origin, Origin::Regenerated);
        assert!(file.save(&path).is_err());
        assert!(path.is_dir());
    }

    #[test]
    fn the_other_fields_read_leniently() {
        for (rest, port, seen, day) in [
            ("last_port = 8080\n", None, 0, None),
            ("last_port = 70000\n", None, 0, None),
            ("last_port = \"27463\"\n", None, 0, None),
            ("last_port = 27463\n", Some(27463), 0, None),
            ("script_seen = 1000\n", None, 0, None),
            ("script_seen = -1\n", None, 0, None),
            ("script_seen = \"2\"\n", None, 0, None),
            ("script_seen = 999\n", None, 999, None),
            ("last_seen_day = -5\n", None, 0, None),
            ("last_seen_day = 1.5\n", None, 0, None),
            ("last_seen_day = 0\n", None, 0, Some(0)),
        ] {
            let (file, origin) = load_lines(&good(rest));
            assert_eq!(origin, Origin::Read, "{rest}");
            assert_eq!(file.last_port, port, "{rest}");
            assert_eq!(file.script_seen, seen, "{rest}");
            assert_eq!(file.last_seen_day, day, "{rest}");
            assert!(
                file.extra.is_empty(),
                "{rest}: known keys are not kept twice"
            );
        }
    }

    #[test]
    fn nothing_secret_is_in_debug_output() {
        let (file, _) = load_lines(&good("last_port = 27463\n"));
        for shown in [
            format!("{file:?}"),
            format!("{file:#?}"),
            format!("{:?}", file.secrets()),
        ] {
            for secret in [K, S, E] {
                assert!(!shown.contains(secret), "{secret} in {shown}");
            }
            assert!(shown.contains("<hidden>"), "{shown}");
        }
        assert!(format!("{file:?}").contains("27463"), "the rest is shown");
    }

    #[test]
    fn the_key_is_compared_whole() {
        let (file, _) = load_lines(&good(""));
        let secrets = file.secrets();
        assert!(secrets.key_matches(K));
        assert!(!secrets.key_matches(S));
        assert!(!secrets.key_matches(&K[..31]));
        assert!(!secrets.key_matches(&format!("{K}0")));
        assert!(!secrets.key_matches(&K.to_uppercase()));
        assert!(!secrets.key_matches(""));
    }

    #[test]
    fn days_count_from_the_epoch_in_utc() {
        use std::time::Duration;
        assert_eq!(unix_day(UNIX_EPOCH), 0);
        assert_eq!(unix_day(UNIX_EPOCH + Duration::from_secs(86_399)), 0);
        assert_eq!(unix_day(UNIX_EPOCH + Duration::from_secs(86_400)), 1);
        // 2025-11-23 is day 20415.
        assert_eq!(
            unix_day(UNIX_EPOCH + Duration::from_secs(20_415 * 86_400 + 3_600)),
            20_415
        );
        assert_eq!(unix_day(UNIX_EPOCH - Duration::from_secs(5)), 0);
    }

    #[test]
    fn the_file_lives_beside_crossfxs_other_local_data() {
        assert_eq!(
            BrowserFile::path(),
            Settings::local_dir().map(|dir| dir.join("browser.toml"))
        );
    }
}
