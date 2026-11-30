//! The place check: an elevated helper runs only as `<Program Files>\CrossFX\<its name>` (driver
//! design rev 3 §3.2 item 7, rev 2 §3.2.1, exit 10; the APO design §4.2).
//!
//! A standard user cannot write `<Program Files>\CrossFX`, so an image there is the one CrossFX's
//! installer put there, and the files beside it (the driver package, the licences) are too. The
//! check must not be fooled by anything that same user can set:
//!
//! - **The folder never comes from the environment.** A user can set `ProgramFiles` in
//!   `HKCU\Environment`, and an elevation that user starts inherits it. The folder is
//!   `SHGetKnownFolderPath(FOLDERID_ProgramFiles)`, which T-U26 shows ignores the process
//!   environment (the design's open point 11, decided here).
//! - **The image's path is resolved, not taken as spelled.** The path the process was started from
//!   ([`std::env::current_exe`], which is `GetModuleFileNameW`) has its 8.3 components expanded
//!   (`GetLongPathNameW`); the file it names is opened and its final path read
//!   (`GetFinalPathNameByHandleW`, through [`std::fs::canonicalize`]), which resolves junctions,
//!   symbolic links and `\\?\` forms.
//! - **What is judged is the file at the started path when the check runs**, opened anew by that
//!   path — not a handle on the mapped, running image (the driver design's §3.2 item 7 words it
//!   so; this is the narrower check, noted for the design's next revision). A file swapped in at
//!   that path after the start would be judged instead of the running image; only an
//!   administrator can do that inside `<Program Files>\CrossFX` (it is the place's premise that a
//!   standard user cannot), and a started path anywhere else fails the comparison below whatever
//!   file it names.
//! - **Both must be the place.** The started path, long-named, must be exactly
//!   `<known folder, long-named>\CrossFX\<name>`, and the final path must be exactly `<the known
//!   folder's final path>\CrossFX\<name>`, each compared as a whole path without regard to case.
//!   The known folder's 8.3 components are expanded just as the started path's are
//!   (`GetLongPathNameW`, which resolves no reparse point), so the first comparison sets long text
//!   against long text whichever spelling either side came in (the gate on wave 2, g1: a known
//!   folder spelt with an 8.3 component, as a `TEMP` such as `C:\Users\RUNNER~1\…` gives the tests'
//!   scratch "Program Files", refused a correct place). So a copy in a
//!   user-writable folder fails both; a junction elsewhere that leads into `<Program
//!   Files>\CrossFX` fails the first (the APO design: "refusing any reparse point on the way" — the
//!   folder such a process was started from stays the user's, and could be re-pointed under it);
//!   and a `<Program Files>\CrossFX` that is itself a link to somewhere else fails the second. A
//!   Program Files folder that an administrator moved with a junction of its own still passes,
//!   because only the known folder itself is resolved on the expected side.
//! - A network path (`\\server\…`, `\\?\UNC\…`) is never the place.
//!
//! [`verdict`] is the rule on resolved facts, tested row by row; [`check_place_in`] does the
//! resolving for a given known folder and started path (tested with a scratch "Program Files", a
//! copy, a junction and an 8.3 path); [`check_place`] is what a helper calls.

use std::fmt;
use std::path::{Path, PathBuf};

use windows::Win32::Storage::FileSystem::GetLongPathNameW;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows_core::{PCWSTR, PWSTR};

use crate::wide;

/// The folder under Program Files CrossFX is installed in.
pub const INSTALL_FOLDER: &str = "CrossFX";

/// Why an image is not in its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaceRefusal {
    /// The image is somewhere else: a copy, another folder, another name.
    NotInPlace {
        /// The image's final path.
        image: String,
        /// Where it must be.
        expected: String,
    },
    /// Started through a reparse point: the started path and the file's final path disagree about
    /// the place (a junction from elsewhere into the place, or a place that leads elsewhere).
    ThroughReparsePoint {
        /// The path the process was started from, 8.3 names expanded.
        started: String,
        /// The file's final path.
        image: String,
    },
    /// A network path.
    Network {
        /// The path.
        path: String,
    },
    /// A path that could not be resolved, or is not a plain drive path once resolved.
    Unresolved {
        /// What could not be resolved.
        what: &'static str,
        /// The path or the error.
        detail: String,
    },
}

impl fmt::Display for PlaceRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotInPlace { image, expected } => {
                write!(f, "the image is {image}, not {expected}")
            }
            Self::ThroughReparsePoint { started, image } => write!(
                f,
                "started as {started}, which is the file {image}: a reparse point lies on the way"
            ),
            Self::Network { path } => write!(f, "{path} is a network path"),
            Self::Unresolved { what, detail } => {
                write!(f, "{what} could not be resolved: {detail}")
            }
        }
    }
}

impl std::error::Error for PlaceRefusal {}

/// The resolved facts [`verdict`] judges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceFacts {
    /// The known folder of Program Files, as the known-folder API names it, 8.3 components
    /// expanded (no reparse point resolved).
    pub known_folder: String,
    /// That folder's final path.
    pub known_folder_final: String,
    /// The path the process was started from, 8.3 components expanded.
    pub started_long: String,
    /// The final path of the file the process was started from.
    pub image_final: String,
}

/// A path as the comparison sees it: `\\?\` dropped, `/` as `\`, no trailing `\`; a network path
/// or anything but a plain `X:\…` drive path refused, as are `.` and `..` components (a resolved
/// path has none).
pub fn normalize(path: &str) -> Result<String, PlaceRefusal> {
    let path = path.replace('/', "\\");
    let network = || PlaceRefusal::Network { path: path.clone() };
    let rest = if let Some(rest) = path.strip_prefix(r"\\?\") {
        if rest
            .get(..4)
            .is_some_and(|head| head.eq_ignore_ascii_case(r"UNC\"))
        {
            return Err(network());
        }
        rest
    } else if let Some(rest) = path.strip_prefix(r"\??\") {
        rest
    } else if path.starts_with(r"\\") {
        return Err(network());
    } else {
        path.as_str()
    };
    let bytes = rest.as_bytes();
    let drive =
        bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
    let unresolved = || PlaceRefusal::Unresolved {
        what: "path",
        detail: path.clone(),
    };
    if !drive {
        return Err(unresolved());
    }
    let trimmed = rest.trim_end_matches('\\');
    // "C:" alone is the drive's root without its separator: keep the one after the colon.
    if trimmed.len() == 2 {
        return Ok(rest[..3].to_owned());
    }
    if trimmed
        .split('\\')
        .skip(1)
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(unresolved());
    }
    Ok(trimmed.to_owned())
}

/// Whether two normalized paths name one place, as Windows compares file names: without regard
/// to case (each character's simple upper case), as a whole path.
#[must_use]
pub fn same_path(a: &str, b: &str) -> bool {
    let fold = |c: char| {
        let mut upper = c.to_uppercase();
        match (upper.next(), upper.next()) {
            (Some(u), None) => u,
            _ => c,
        }
    };
    a.chars().map(fold).eq(b.chars().map(fold))
}

/// `<folder>\CrossFX\<file_name>`.
fn in_place(folder: &str, file_name: &str) -> String {
    format!(
        "{}\\{INSTALL_FOLDER}\\{file_name}",
        folder.trim_end_matches('\\')
    )
}

/// The rule (module docs) on resolved facts: `Ok` only when the started path is
/// `<known folder>\CrossFX\<file_name>` and the file's final path is `<the known folder's final
/// path>\CrossFX\<file_name>`.
pub fn verdict(facts: &PlaceFacts, file_name: &str) -> Result<(), PlaceRefusal> {
    if file_name.is_empty() || file_name.contains(['\\', '/', ':']) {
        return Err(PlaceRefusal::Unresolved {
            what: "the helper's file name",
            detail: file_name.to_owned(),
        });
    }
    let known = normalize(&facts.known_folder)?;
    let known_final = normalize(&facts.known_folder_final)?;
    let started = normalize(&facts.started_long)?;
    let image = normalize(&facts.image_final)?;
    let started_ok = same_path(&started, &in_place(&known, file_name));
    let image_ok = same_path(&image, &in_place(&known_final, file_name));
    match (started_ok, image_ok) {
        (true, true) => Ok(()),
        (true, false) | (false, true) => Err(PlaceRefusal::ThroughReparsePoint { started, image }),
        (false, false) => Err(PlaceRefusal::NotInPlace {
            image,
            expected: in_place(&known, file_name),
        }),
    }
}

/// The final path of `path` (a file or a folder): `GetFinalPathNameByHandleW` on a handle to it,
/// which [`std::fs::canonicalize`] is on Windows.
fn final_path(path: &Path, what: &'static str) -> Result<String, PlaceRefusal> {
    let resolved = std::fs::canonicalize(path).map_err(|error| PlaceRefusal::Unresolved {
        what,
        detail: format!("{}: {error}", path.display()),
    })?;
    Ok(resolved.to_string_lossy().into_owned())
}

/// `path` with its 8.3 components expanded (`GetLongPathNameW`); the file must exist. A refusal
/// names it "the started path".
pub fn long_path(path: &Path) -> Result<String, PlaceRefusal> {
    long_path_of(path, "the started path")
}

/// [`long_path`], a refusal naming the path `what`. `GetLongPathNameW` only replaces each
/// component's short name by its long one: it follows no junction or link, so a reparse point on
/// the way stays in the text.
#[allow(unsafe_code)]
fn long_path_of(path: &Path, what: &'static str) -> Result<String, PlaceRefusal> {
    let text = path.to_string_lossy();
    let wide_path = wide(&text);
    let unresolved = |detail: String| PlaceRefusal::Unresolved { what, detail };
    let mut buffer = vec![0_u16; 512];
    loop {
        // SAFETY: `wide_path` is a NUL-terminated wide string that outlives the call; `buffer` is a
        // writable slice whose length the binding passes.
        let written =
            unsafe { GetLongPathNameW(PCWSTR(wide_path.as_ptr()), Some(buffer.as_mut_slice())) };
        let written = usize::try_from(written).unwrap_or(usize::MAX);
        if written == 0 {
            return Err(unresolved(format!(
                "{text}: {}",
                std::io::Error::last_os_error()
            )));
        }
        if written < buffer.len() {
            return Ok(String::from_utf16_lossy(&buffer[..written]));
        }
        // Too small: `written` is the size needed, with the terminator.
        if written > 32_768 {
            return Err(unresolved(format!("{text}: longer than a Windows path")));
        }
        buffer.resize(written + 1, 0);
    }
}

/// The known folder of Program Files of this process's view, by the known-folder API.
#[allow(unsafe_code)]
pub fn program_files() -> Result<PathBuf, PlaceRefusal> {
    // SAFETY: a known folder id and no token; the string returned is ours to free, which is done
    // below once it is copied.
    let path: PWSTR =
        unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None) }.map_err(
            |error| PlaceRefusal::Unresolved {
                what: "the known folder of Program Files",
                detail: error.to_string(),
            },
        )?;
    // SAFETY: a NUL-terminated wide string the call allocated.
    let text = unsafe { path.to_string() };
    // SAFETY: allocated by the shell with the COM allocator, freed once.
    unsafe { CoTaskMemFree(Some(path.0.cast_const().cast())) };
    text.map(PathBuf::from)
        .map_err(|error| PlaceRefusal::Unresolved {
            what: "the known folder of Program Files",
            detail: error.to_string(),
        })
}

/// The facts for a known folder and a started path, resolved through the file system: both
/// long-named alike, so the started path's text is compared with the known folder's in one
/// spelling, and each final path read.
pub fn resolve(known_folder: &Path, started: &Path) -> Result<PlaceFacts, PlaceRefusal> {
    const KNOWN: &str = "the known folder of Program Files";
    Ok(PlaceFacts {
        known_folder: long_path_of(known_folder, KNOWN)?,
        known_folder_final: final_path(known_folder, KNOWN)?,
        started_long: long_path(started)?,
        image_final: final_path(started, "the image")?,
    })
}

/// The check for a given known folder and started path: [`resolve`], then [`verdict`]. Returns
/// the image's final path, which is where the files beside it are read from.
pub fn check_place_in(
    known_folder: &Path,
    started: &Path,
    file_name: &str,
) -> Result<PathBuf, PlaceRefusal> {
    let facts = resolve(known_folder, started)?;
    verdict(&facts, file_name)?;
    Ok(PathBuf::from(normalize(&facts.image_final)?))
}

/// The check a helper makes before any change: this process's image is `<Program
/// Files>\CrossFX\<file_name>`, by the rule of the module docs. Returns the image's final path.
pub fn check_place(file_name: &str) -> Result<PathBuf, PlaceRefusal> {
    let known = program_files()?;
    let started = std::env::current_exe().map_err(|error| PlaceRefusal::Unresolved {
        what: "the started path",
        detail: error.to_string(),
    })?;
    check_place_in(&known, &started, file_name)
}

/// This process's place verdict, kept once the check has run, for a thread that must not run the
/// check itself: a watchdog that acts while the main thread may be stuck in SetupAPI or a
/// co-installer holding the loader lock. [`check_place`] loads shell code and opens files, so it
/// could block there; [`Verdict::passed`] is one atomic load and never blocks (wave 2 fix round 2,
/// r2). The main thread records each check's result ([`Verdict::record`]) — before the watchdog is
/// armed and again where a change begins; until then the verdict is unknown and counts as not
/// passed.
#[derive(Debug)]
pub struct Verdict(std::sync::atomic::AtomicU8);

const UNKNOWN: u8 = 0;
const PASSED: u8 = 1;
const FAILED: u8 = 2;

impl Verdict {
    /// Unknown: no check has run yet.
    #[must_use]
    pub const fn new() -> Self {
        Self(std::sync::atomic::AtomicU8::new(UNKNOWN))
    }

    /// Record a check's result.
    pub fn record(&self, passed: bool) {
        self.0.store(
            if passed { PASSED } else { FAILED },
            std::sync::atomic::Ordering::Release,
        );
    }

    /// The recorded result, if a check has run.
    #[must_use]
    pub fn known(&self) -> Option<bool> {
        match self.0.load(std::sync::atomic::Ordering::Acquire) {
            PASSED => Some(true),
            FAILED => Some(false),
            _ => None,
        }
    }

    /// Whether a check has run and passed: unknown counts as not passed. One atomic load.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.known() == Some(true)
    }
}

impl Default for Verdict {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAME: &str = "crossfx-driver-setup.exe";
    const PF: &str = r"C:\Program Files";
    const PLACE: &str = r"C:\Program Files\CrossFX\crossfx-driver-setup.exe";

    fn facts(started: &str, image: &str) -> PlaceFacts {
        PlaceFacts {
            known_folder: PF.into(),
            known_folder_final: format!(r"\\?\{PF}"),
            started_long: started.into(),
            image_final: image.into(),
        }
    }

    // ---- the kept verdict a watchdog reads (r2) ----------------------------------------------

    #[test]
    fn the_kept_verdict_is_not_passed_until_a_check_passed() {
        static KEPT: Verdict = Verdict::new();
        assert_eq!(KEPT.known(), None);
        assert!(!KEPT.passed(), "unknown counts as not passed");
        KEPT.record(false);
        assert_eq!(KEPT.known(), Some(false));
        assert!(!KEPT.passed());
        KEPT.record(true);
        assert_eq!(KEPT.known(), Some(true));
        assert!(KEPT.passed());
        // Read from another thread, as the watchdog does.
        assert!(std::thread::spawn(|| KEPT.passed()).join().expect("joins"));
        assert_eq!(Verdict::default().known(), None);
    }

    // ---- T-U26, the rule on resolved facts ----------------------------------------------------

    #[test]
    fn the_installed_image_passes() {
        assert_eq!(
            verdict(&facts(PLACE, &format!(r"\\?\{PLACE}")), NAME),
            Ok(())
        );
    }

    #[test]
    fn the_installed_image_passes_in_any_case_and_any_long_form() {
        let started = r"c:\PROGRAM FILES\crossfx\CROSSFX-DRIVER-SETUP.EXE";
        assert_eq!(verdict(&facts(started, PLACE), NAME), Ok(()));
        assert_eq!(
            verdict(&facts(&format!(r"\\?\{PLACE}"), PLACE), NAME),
            Ok(())
        );
        assert_eq!(
            verdict(&facts(&PLACE.replace('\\', "/"), PLACE), NAME),
            Ok(())
        );
    }

    #[test]
    fn a_copy_in_a_user_writable_folder_is_refused() {
        let copy = r"C:\Users\u\Downloads\crossfx-driver-setup.exe";
        assert!(matches!(
            verdict(&facts(copy, copy), NAME),
            Err(PlaceRefusal::NotInPlace { .. })
        ));
    }

    #[test]
    fn a_forged_program_files_folder_is_not_the_place() {
        // The variable said C:\Users\u\pf; the known folder did not follow it, so an image under
        // the forged folder is just another copy.
        let forged = r"C:\Users\u\pf\CrossFX\crossfx-driver-setup.exe";
        assert!(matches!(
            verdict(&facts(forged, forged), NAME),
            Err(PlaceRefusal::NotInPlace { .. })
        ));
    }

    #[test]
    fn a_junction_from_elsewhere_into_the_place_is_refused() {
        // C:\Users\u\j is a junction to C:\Program Files\CrossFX: the file is the real one, but the
        // process's folder is the user's.
        let through = r"C:\Users\u\j\crossfx-driver-setup.exe";
        assert!(matches!(
            verdict(&facts(through, &format!(r"\\?\{PLACE}")), NAME),
            Err(PlaceRefusal::ThroughReparsePoint { .. })
        ));
    }

    #[test]
    fn a_place_that_leads_elsewhere_is_refused() {
        // C:\Program Files\CrossFX itself a link to a user's folder.
        let elsewhere = r"\\?\C:\Users\u\evil\crossfx-driver-setup.exe";
        assert!(matches!(
            verdict(&facts(PLACE, elsewhere), NAME),
            Err(PlaceRefusal::ThroughReparsePoint { .. })
        ));
    }

    #[test]
    fn a_program_files_moved_by_an_administrator_still_passes() {
        let moved = PlaceFacts {
            known_folder: PF.into(),
            known_folder_final: r"\\?\D:\Programs".into(),
            started_long: PLACE.into(),
            image_final: r"\\?\D:\Programs\CrossFX\crossfx-driver-setup.exe".into(),
        };
        assert_eq!(verdict(&moved, NAME), Ok(()));
    }

    #[test]
    fn near_misses_are_refused_as_whole_paths() {
        for other in [
            r"C:\Program Files\CrossFX2\crossfx-driver-setup.exe",
            r"C:\Program Files\CrossFX\sub\crossfx-driver-setup.exe",
            r"C:\Program Files\CrossFX\crossfx-driver-setup.exe.exe",
            r"C:\Program Files\CrossFX\crossfx-apo-setup.exe",
            r"C:\Program Files (x86)\CrossFX\crossfx-driver-setup.exe",
            r"D:\Program Files\CrossFX\crossfx-driver-setup.exe",
        ] {
            assert!(
                matches!(
                    verdict(&facts(other, other), NAME),
                    Err(PlaceRefusal::NotInPlace { .. })
                ),
                "{other}"
            );
        }
    }

    #[test]
    fn network_paths_are_never_the_place() {
        for path in [
            r"\\server\share\CrossFX\crossfx-driver-setup.exe",
            r"\\?\UNC\server\share\CrossFX\crossfx-driver-setup.exe",
            r"\\?\unc\server\share\x.exe",
        ] {
            assert!(
                matches!(
                    verdict(&facts(path, PLACE), NAME),
                    Err(PlaceRefusal::Network { .. })
                ),
                "{path}"
            );
            assert!(
                matches!(
                    verdict(&facts(PLACE, path), NAME),
                    Err(PlaceRefusal::Network { .. })
                ),
                "{path}"
            );
        }
    }

    #[test]
    fn unresolved_or_relative_paths_are_refused() {
        for path in [
            r"Program Files\CrossFX\crossfx-driver-setup.exe",
            r"C:\Program Files\CrossFX\..\CrossFX\crossfx-driver-setup.exe",
            r"C:\Program Files\.\CrossFX\crossfx-driver-setup.exe",
            r"C:\Program Files\\CrossFX\crossfx-driver-setup.exe",
            r"\\.\C:\Program Files\CrossFX\crossfx-driver-setup.exe",
            "",
        ] {
            assert!(
                matches!(
                    verdict(&facts(path, PLACE), NAME),
                    Err(PlaceRefusal::Unresolved { .. } | PlaceRefusal::Network { .. })
                ),
                "{path:?}"
            );
        }
        for name in ["", r"x\crossfx-driver-setup.exe", "a/b.exe", "c:x.exe"] {
            assert!(matches!(
                verdict(&facts(PLACE, PLACE), name),
                Err(PlaceRefusal::Unresolved { .. })
            ));
        }
    }

    #[test]
    fn normalize_keeps_a_drive_root_and_drops_trailing_separators() {
        assert_eq!(normalize(r"C:\").as_deref(), Ok(r"C:\"));
        assert_eq!(normalize(r"\\?\C:\").as_deref(), Ok(r"C:\"));
        assert_eq!(
            normalize(r"C:\Program Files\").as_deref(),
            Ok(r"C:\Program Files")
        );
        assert_eq!(normalize(r"\??\C:\x").as_deref(), Ok(r"C:\x"));
    }

    #[test]
    fn same_path_folds_case_beyond_ascii() {
        assert!(same_path(r"C:\Программы\Ä", r"c:\пРОГРАММЫ\ä"));
        assert!(!same_path(r"C:\a", r"C:\a\"));
        assert!(!same_path(r"C:\ab", r"C:\a"));
    }
}
